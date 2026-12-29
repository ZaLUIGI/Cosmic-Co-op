// Path tracing (see PLAN.md, "Path tracing"). Compiled after uber.wgsl with PATHTRACE defined, so
// that a surface a ray hits is shaded by the uber shader's own GX code: the draw's vertices go
// through `transform` and its texture stages through `tev_combine`, with its blocks in `pc`.
//
// The scene is what the game drew this frame of its 3D world: the solid surfaces in the main
// camera's view, in that camera's eye space (x right, y up, looking down -z, the camera at the
// origin). `cs_scene` puts each draw's triangles there for the acceleration structure, which is
// built anew each frame; `cs_sky` makes a picture of the sky all round the camera; `cs_direct`
// finds what each pixel shows and how much of the game's lights reaches it (every pixel, every
// picture: shadows are where things are now); `cs_bounce` traces the light from around, for one
// pixel in four of them each picture where the game's own denoiser fills in the rest. The raster
// pass multiplies the surface's own colour by the light both find (`traced_light` in uber.wgsl).
//
// The driver puts all of a function's code at each place it is called (kept as calls, functions
// lost the graphics device on an RTX 5090 at the first level, slow up to then): the functions
// that meet surfaces and shade them are each called from one place, in loops, so that the game's
// material code (the vertex work and the texture stages) is in the shader as few times as it can
// be. Called from everywhere, it came to 3.8 MB, and took a minute to compile.
// (No exact rounding is needed here, as the raster pass's pipelines need it: see tools/shaders.)
//#fuse

// A draw of the scene.
struct Record {
    blocks: Blocks,
    // Where its vertices and indices are: 0-15 a buffer of kept geometry, 16 the frame's own.
    vertex_buffer: u32,
    index_buffer: u32,
    // What is added to each of its indices, and its first index.
    first_vertex: u32,
    first_index: u32,
    // Its first corner in `corners` (three a triangle), and how many it has.
    first_corner: u32,
    corners: u32,
    // Where its corners' vertex work is in `made`, and how many words a corner's takes.
    first_made: u32,
    made_words: u32,
    // Each texture unit's texture (low half) and sampler (high half) in `textures` and `samplers`.
    units: array<u32, 8>,
    // Bit 0: alpha tested; bit 1: its faces are the other way round (it culls front faces); bit 2:
    // where it was in the picture before is known (`prev_matrices` and `prev_xf` in its blocks);
    // bit 3: the game's lights light it; bits 4 and 5: it is seen through, a glow by its alpha
    // (see trace.rs); bit 7: its own rays pass it (see `not_by`); bit 10: it is a solid surface
    // (not the sky, nor seen through, nor a glow); bit 11: its textures move over it. Bits 12-23:
    // its lights, as `direct_light` takes them: the brightest of those that light from afar (its
    // number, 8 for none: four bits), then a bit each, which of the eight light from afar.
    flags: u32,
    // What its surface is made of beside its colour, where that is told (see `material_at`): the
    // slots of its normal map (low half) and its material map in `textures`, 0 for none; then
    // the maps' sampler's slot (low half), the texture coordinate they are read by (bits 16-19)
    // and the unit of the texture its colour is from (bits 20-22), where it has one such (bit
    // 23), whether it is told at all (bit 24), whether it has a normal map and a material map
    // (bits 25 and 26), whether they are laid mirrored across and down where the texture repeats
    // (bits 27 and 28) and whether some of its texels give light of their own (bit 29); then its
    // roughness (low byte) and how much of a metal it is, 0-255 each.
    material: array<u32, 3>,
}

struct Trace {
    // The main camera's viewport in render-target pixels (its height may be negative), and its
    // projection (transform registers 0x20-0x23).
    view_x: f32,
    view_y: f32,
    view_w: f32,
    view_h: f32,
    p0: f32,
    p1: f32,
    p2: f32,
    p3: f32,
    // This picture's shift of a part of a pixel, as `jitter_shift` has it.
    jitter_x: f32,
    jitter_y: f32,
    width: u32,
    height: u32,
    // Counts up a frame at a time: each frame's rays go other ways.
    frame: u32,
    bounces: u32,
    // Bits 0-3: what to show instead (a development aid: `SB4_PT_DEBUG`); bit 4: the ray tracer
    // takes the other side of a triangle for its front from the console (see `cs_scene`); bit 5:
    // the guides DLSS Ray Reconstruction denoises by are wanted (`out_albedo` and the others).
    flags: u32,
    records: u32,
    corners: u32,
    // What the game's light colours and the sky are multiplied by.
    light_gain: f32,
    sky_gain: f32,
    // How wide a pixel is, in radians at the centre of the picture.
    pixel_angle: f32,
    // The record whose lights light the surfaces the game does not light (their light is in
    // their colours: see `cs_bounce`), or NO_RECORD.
    light_record: u32,
    // The shift of the picture before, as `jitter_x` and `jitter_y`.
    jitter_before_x: f32,
    jitter_before_y: f32,
    // How many paths a pixel's light from around is the average of (1 to 4).
    paths: u32,
    // The first of the game's glows in `records` (they are the last), or `records` if none.
    glow_record: u32,
    // The light from around is traced for one pixel of each `rate` by `rate` of them, 1 or 2: the
    // `phase`th (across, then down), another each picture.
    rate: u32,
    phase: u32,
    // How many of the game's glows there are, from `glow_record` on (other records follow them).
    glows: u32,
    // The turn (a quaternion) from where the game's main light is now to where the shadows of the
    // lights from afar are cast from: the game moves its lights as the player goes from one part
    // of a level to another, and its light from afar, which casts the shadows, swung them all
    // round with it (see `Renderer::steady_sun`).
    sun_turn: vec4<f32>,
}

// `v` turned by the quaternion `q`.
fn turned_by(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

const NO_RECORD: u32 = 0xFFFFFFFFu;

var<immediate> trace: Trace;

struct Words {
    w: array<u32>,
}

@group(0) @binding(1) var<storage, read> records: array<Record>;
@group(0) @binding(2) var scene: acceleration_structure;
@group(0) @binding(3) var<storage, read> vertex_words: binding_array<Words, 17>;
@group(0) @binding(4) var<storage, read> index_words: binding_array<Words, 17>;
@group(0) @binding(5) var textures: binding_array<texture_2d<f32>, 4096>;
@group(0) @binding(6) var samplers: binding_array<sampler, 512>;
// The scene's corners, three floats each, in eye space.
@group(0) @binding(7) var<storage, read_write> corners: array<f32>;
// Each corner's vertex work, as the game's vertex stage does it (`transform`), in its draw's
// order (not the scene's: see `cs_scene`): its two colours, its normal in eye space (not of unit
// length), then each texture coordinate it makes (three floats each). Made by `cs_scene` for
// `surface` and `stages_color`.
@group(0) @binding(19) var<storage, read_write> made: array<f32>;
// The light each pixel's surface takes in: that of the game's lights, which its colour multiplies
// (with the light from around: `out_around`), and specular, added; and the surface's normal (xyz,
// in eye space) and distance in front of the camera (w, 0 where no surface is), for the denoiser.
@group(0) @binding(8) var out_direct: texture_storage_2d<rgba16float, write>;
@group(0) @binding(9) var out_specular: texture_storage_2d<rgba16float, write>;
@group(0) @binding(10) var out_guide: texture_storage_2d<rgba16float, write>;
// The sky all round the camera, in linear light (octahedral: see `octahedron`).
@group(0) @binding(11) var sky_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var sky_map: texture_2d<f32>;
@group(0) @binding(13) var sky_sampler: sampler;
// Where each pixel's surface was in the picture before: how far it moved, from there to here, in
// render-target pixels (xy), its distance in front of the camera then (z), and whether that is
// known (w: 1, else 0).
@group(0) @binding(14) var out_motion: texture_storage_2d<rgba16float, write>;
// What DLSS Ray Reconstruction denoises the picture by, where it does: the colours of what each
// pixel shows, diffuse and specular, and its normal (in eye space) and roughness.
@group(0) @binding(15) var out_albedo: texture_storage_2d<rgba16float, write>;
@group(0) @binding(16) var out_specular_albedo: texture_storage_2d<rgba16float, write>;
@group(0) @binding(17) var out_normal_roughness: texture_storage_2d<rgba16float, write>;
// The light of the nearest surface seen through along each pixel's ray (see `see_through_light`):
// as a part of its light in the open (rgb), and its distance in front of the camera (a, 0 where
// there is none). Twice as wide as the picture: what the nearest surface seen through reflects is
// in the right half, with its own distance (that may be water or ice, shown as it is).
// (Read as one picture with the light by the raster pass, which has no binding to spare.)
@group(0) @binding(18) var out_see_through: texture_storage_2d<rgba16float, write>;
// The light from around, as a part of the light in the open, of the pixels `cs_bounce` traces (a:
// 1 where one is); as `out_specular`, a picture of those pixels alone.
@group(0) @binding(20) var out_around: texture_storage_2d<rgba16float, write>;
// What each pixel shows, from `cs_direct` for `cs_bounce`: the record (or NO_RECORD) and triangle
// met, the place in it (`pack2x16unorm`), and the ambient light's part of the light in the open
// (`Shares::around`, ten bits a colour).
struct Met {
    record: u32,
    prim: u32,
    bary: u32,
    around: u32,
    // How far along the pixel's ray it is.
    t: f32,
}
@group(0) @binding(21) var<storage, read_write> met: array<Met>;
// How much of what is seen the game's lights reach (see `LEAST_AROUND`): `lit` and `seen` add up
// over this picture's pixels, one in 64 of them, and `open` is what came of the pictures before.
// And how far it is under a roof, 0-1 (see `ROOF`): `sky` of `rays` rays, sent from as many of the
// pixels to all sides of the main light, met nothing.
struct Openness {
    lit: atomic<u32>,
    seen: atomic<u32>,
    open: f32,
    known: u32,
    sky: atomic<u32>,
    rays: atomic<u32>,
    roofed: f32,
    unused: u32,
}
@group(0) @binding(22) var<storage, read_write> openness: Openness;
// Of each solid draw of the scene, how much it gives light of its own, 0-1, all of it (`whole.x`;
// see `cs_material`): lava, embers. Such a surface is not shaded, and lights what is near it. The
// colour it was told by, what it shows on the whole (`whole.yzw`), and how much of that the game's
// glows that lie on it add (`glows.xyz`): the light it gives is its own colour where a ray meets
// it, and that much more. Of a glow of the game's, `whole.x` is `glow_mark` in the pictures where
// it lies on such a surface: its light is in that surface's already.
struct Emits {
    whole: vec4<f32>,
    glows: vec4<f32>,
}
@group(0) @binding(23) var<storage, read_write> emits: array<Emits>;
// What `cs_material`'s threads add up for each draw, a place on it each, for `cs_material_end` to
// make `emits` of: eight words a draw. The colour it shows there (three floats, as bits, summed
// by each place's weight), its own colour without the game's glows on it (three), the weights'
// sum, and, for a glow, the draw it lies on, plus one (0: none).
@group(0) @binding(26) var<storage, read_write> gathered: array<atomic<u32>>;
// What the layer seen through (`cs_layer`) is traced again by, `cs_layer_pick` and `cs_layer_fix`:
// the number of pixels picked, what an indirect dispatch of 64 threads a group reads (a group for
// each 64), the traced pixels' results (`LAYER_WORDS` words each, in the order of the quarter of
// the pixels `cs_layer` traces), then the picked pixels, as their place in the picture.
@group(0) @binding(27) var<storage, read_write> layer_work: array<atomic<u32>>;
// What the surface each pixel shows is made of does to its light (see `cs_direct`), for the
// denoiser's last pass, which puts the light together: every pixel's, with no noise, so that the
// relief and the grain of a surface are as sharp as its texture, whatever is smoothed of the
// light itself. `out_shade`: what the relief makes of the part of the lights that cast shadows
// (x: it is multiplied by this) and of the others' (y: this is added), with what its material
// keeps of its diffuse light in both; and the two numbers the shadow on its highlights is told
// by, from the lights' part as denoised (z, w: see `Relieved`). `out_highlight`: the
// highlights the lights that cast shadows give it, with nothing in the way (the display's
// signal, added), and in alpha what is multiplied into the light from around.
@group(0) @binding(24) var out_shade: texture_storage_2d<rgba16float, write>;
@group(0) @binding(25) var out_highlight: texture_storage_2d<rgba16float, write>;

// The texture units of the draw being shaded: their textures and samplers.
var<private> cur_record: u32;

fn unit_tex_of(map: u32) -> u32 {
    return records[cur_record].units[map] & 0xFFFFu;
}

fn unit_smp_of(map: u32) -> u32 {
    return records[cur_record].units[map] >> 16u;
}

// Instance masks: solid surfaces, alpha tested ones, the sky, and what is seen through.
const MASK_SOLID: u32 = 1u;
const MASK_CUT: u32 = 2u;
const MASK_SKY: u32 = 4u;
const MASK_SEE_THROUGH: u32 = 8u;
// What rays meet: all but the sky and the game's glows (see `glow_light_to`).
const MASK_SCENE: u32 = MASK_SOLID | MASK_CUT | MASK_SEE_THROUGH;
const MASK_SOLIDS: u32 = MASK_SOLID | MASK_CUT;
const MASK_GLOWS: u32 = 16u;
// Solid surfaces the game cuts to what stands in some volumes once drawn: seen, and not met else.
const MASK_CUT_OFF: u32 = 32u;
const FRAME_BUFFER: u32 = 16u;

// How far a bounced ray looks for surfaces (game units: Mario is some 150 tall): past it, it is
// in the open, and the light from around is as the game's ambient light gives it.
const OPEN_DISTANCE: f32 = 600.0;
// What stands closer than this to a surface (in the direction a bounce goes) takes up to 40%
// (`NEAR_KEEP`) of the light from around: in corners, nooks and under what stands on it. (Taking
// up to half from 200 units, narrow passages came out darker than the game draws them.)
const NEAR_DISTANCE: f32 = 120.0;
const NEAR_KEEP: f32 = 0.6;

// In a reflection, the light a lit surface gets from around, as a share of the game's ambient
// light (see `light_along`).
const END_AMBIENT: f32 = 0.5;
// The most light one bounce may bring, against the fireflies of rare bright paths.
const MOST_LIGHT: f32 = 8.0;
// How far a ray leaves its surface before it looks for others, against hitting the surface itself,
// and the layers the game lays a hair over it.
fn ray_offset(p: vec3<f32>) -> f32 {
    return 0.03 + length(p) * 4e-4;
}

// ---------------------------------------------------------------------------------------------
// Random numbers.
// ---------------------------------------------------------------------------------------------

var<private> seed: u32;

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn rand() -> f32 {
    seed = pcg(seed);
    return f32(seed >> 8u) / 16777216.0;
}

// Where a pixel comes along a Hilbert curve through its block of 64 by 64: pixels close by come
// close together.
fn along_curve(p: vec2<u32>) -> u32 {
    var x = p.x & 63u;
    var y = p.y & 63u;
    var index = 0u;
    for (var side = 32u; side > 0u; side >>= 1u) {
        let right = select(0u, 1u, (x & side) != 0u);
        let down = select(0u, 1u, (y & side) != 0u);
        index += side * side * ((3u * right) ^ down);
        if (down == 0u) {
            if (right == 1u) {
                x = 63u - x;
                y = 63u - y;
            }
            let t = x;
            x = y;
            y = t;
        }
    }
    return index;
}

// Two numbers (0-1) for pixel `p` this frame that fill the square evenly, over the pixels around
// it and over the frames: the additive sequence of the plastic number (R2, M. Roberts), walked
// along a Hilbert curve and on a stride each frame, as Intel's XeGTAO does. Rays sent by them are
// spread evenly where random ones bunch, so their average settles in far fewer, and what is left
// is fine grain, which the denoiser takes out, not blotches. `which` picks another such pair.
fn even_pair(p: vec2<u32>, which: u32) -> vec2<f32> {
    let n = along_curve(p) + 288u * (trace.frame & 63u);
    return fract(vec2<f32>(0.5) + f32(n) * vec2<f32>(0.7548776662, 0.5698402909) + f32(which) * vec2<f32>(0.3819660113, 0.7236067977));
}

// Two directions at right angles to unit vector `n` (Duff and others, "Building an Orthonormal
// Basis, Revisited").
fn tangent(n: vec3<f32>) -> vec3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return vec3<f32>(1.0 + s * n.x * n.x * a, s * b, -s * n.x);
}

fn bitangent(n: vec3<f32>) -> vec3<f32> {
    let s = select(-1.0, 1.0, n.z >= 0.0);
    let a = -1.0 / (s + n.z);
    let b = n.x * n.y * a;
    return vec3<f32>(b, s + n.y * n.y * a, -n.y);
}

// A direction about `n`, more of them the nearer they are to it (as diffuse light falls), picked
// by two numbers.
fn cosine_dir(n: vec3<f32>, by: vec2<f32>) -> vec3<f32> {
    let r = sqrt(by.x);
    let phi = 6.2831853 * by.y;
    return normalize(tangent(n) * (r * cos(phi)) + bitangent(n) * (r * sin(phi)) + n * sqrt(max(0.0, 1.0 - by.x)));
}

// A direction within `angle` radians of `d` (a light's width, which softens its shadows), picked
// by two numbers.
fn cone_dir(d: vec3<f32>, angle: f32, by: vec2<f32>) -> vec3<f32> {
    let r = angle * sqrt(by.x);
    let phi = 6.2831853 * by.y;
    return normalize(d + (tangent(d) * cos(phi) + bitangent(d) * sin(phi)) * r);
}

// Unit direction `d` as a place in the octahedral picture of all directions, 0-1 across and down.
fn octahedron(d: vec3<f32>) -> vec2<f32> {
    let n = d / (abs(d.x) + abs(d.y) + abs(d.z));
    var p = n.xy;
    if (n.z < 0.0) {
        p = (1.0 - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0));
    }
    return p * 0.5 + 0.5;
}

fn from_octahedron(uv: vec2<f32>) -> vec3<f32> {
    let p = uv * 2.0 - 1.0;
    var n = vec3<f32>(p, 1.0 - abs(p.x) - abs(p.y));
    if (n.z < 0.0) {
        n = vec3<f32>((1.0 - abs(n.yx)) * select(vec2<f32>(-1.0), vec2<f32>(1.0), n.xy >= vec2<f32>(0.0)), n.z);
    }
    return normalize(n);
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn at_most(c: vec3<f32>, most: f32) -> vec3<f32> {
    let l = luminance(c);
    return select(c, c * (most / l), l > most);
}

// ---------------------------------------------------------------------------------------------
// The scene's draws.
// ---------------------------------------------------------------------------------------------

// The draw being shaded.
var<private> rec: Record;

fn use_record(r: u32) {
    rec = records[r];
    pc = rec.blocks;
    // Albedo mode (see `transform`), and nothing of the raster pass's own.
    pc.native_lod |= 0x80000u;
    pc.motion = 0u;
    pc.out_scale = 0u;
    pc.hdr_units = 0u;
    cur_record = r;
}

fn vword(buffer: u32, i: u32) -> u32 {
    return vertex_words[buffer].w[i];
}

fn vfloat(buffer: u32, i: u32) -> f32 {
    return bitcast<f32>(vertex_words[buffer].w[i]);
}

fn bytes(w: u32) -> vec4<u32> {
    return vec4<u32>(w & 255u, (w >> 8u) & 255u, (w >> 16u) & 255u, w >> 24u);
}

// Vertex `v` of buffer `buffer`, as the vertex shader takes it in (see `sb4_gx::vertex::Vertex`:
// 33 words).
fn vertex_at(buffer: u32, v: u32) -> VertexIn {
    let b = v * 33u;
    var out: VertexIn;
    out.position = vec3<f32>(vfloat(buffer, b), vfloat(buffer, b + 1u), vfloat(buffer, b + 2u));
    out.normal = vec3<f32>(vfloat(buffer, b + 3u), vfloat(buffer, b + 4u), vfloat(buffer, b + 5u));
    out.binormal = vec3<f32>(vfloat(buffer, b + 6u), vfloat(buffer, b + 7u), vfloat(buffer, b + 8u));
    out.tangent = vec3<f32>(vfloat(buffer, b + 9u), vfloat(buffer, b + 10u), vfloat(buffer, b + 11u));
    out.color0 = unpack4x8unorm(vword(buffer, b + 12u));
    out.color1 = unpack4x8unorm(vword(buffer, b + 13u));
    out.tc01 = vec4<f32>(vfloat(buffer, b + 14u), vfloat(buffer, b + 15u), vfloat(buffer, b + 16u), vfloat(buffer, b + 17u));
    out.tc23 = vec4<f32>(vfloat(buffer, b + 18u), vfloat(buffer, b + 19u), vfloat(buffer, b + 20u), vfloat(buffer, b + 21u));
    out.tc45 = vec4<f32>(vfloat(buffer, b + 22u), vfloat(buffer, b + 23u), vfloat(buffer, b + 24u), vfloat(buffer, b + 25u));
    out.tc67 = vec4<f32>(vfloat(buffer, b + 26u), vfloat(buffer, b + 27u), vfloat(buffer, b + 28u), vfloat(buffer, b + 29u));
    out.mtx0 = bytes(vword(buffer, b + 30u));
    out.mtx1 = bytes(vword(buffer, b + 31u));
    out.mtx2 = bytes(vword(buffer, b + 32u));
    return out;
}

// The vertex at corner `k` of the draw being shaded (as the game gave it, not as `cs_scene` may
// have turned it round).
fn corner_vertex(k: u32) -> VertexIn {
    let v = index_words[rec.index_buffer].w[rec.first_index + k] + rec.first_vertex;
    return vertex_at(rec.vertex_buffer, v);
}

// Whether the draw being shaded has its triangles' corners the other way round in the scene.
fn turned() -> bool {
    return ((rec.flags >> 1u) & 1u) != ((trace.flags >> 4u) & 1u);
}

// The scene: each draw's triangles in eye space, one corner a thread. A triangle the console
// takes for facing the camera looks clockwise from it; the ray tracer's front is clockwise too
// unless `trace.flags` bit 4 says not (Vulkan's is not: see `trace::Options::flip`). Corners 1
// and 2 are swapped where the two differ, and
// where the draw culls front faces, so that the ray tracer's back faces are always those the
// console culls.
@compute @workgroup_size(64)
fn cs_scene(@builtin(global_invocation_id) id: vec3<u32>, @builtin(num_workgroups) groups: vec3<u32>) {
    let corner = id.x + id.y * groups.x * 64u;
    if (corner >= trace.corners) {
        return;
    }
    // The last draw that starts at or before this corner.
    var lo = 0u;
    var hi = trace.records;
    while (hi - lo > 1u) {
        let mid = (lo + hi) / 2u;
        if (records[mid].first_corner <= corner) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    use_record(lo);
    var k = corner - rec.first_corner;
    let j = k % 3u;
    if (turned() && j != 0u) {
        k = k - j + 3u - j;
    }
    let v = corner_vertex(k);
    var p = eye_position(v.position, v.mtx0.x);
    // A corner placed by numbers that are not (a matrix of the game's that has gone infinite, or
    // not a number) leaves its triangle out: a triangle with a corner whose first number is not a
    // number is none at all to the ray tracer, where one that reached to the infinite would
    // stand in front of every ray, and the bounds of all the scene with it. (The game's own
    // drawing does not show it either.)
    if (!all(abs(p) < vec3<f32>(1e30))) {
        p.x = bitcast<f32>(0x7FC00000u | (corner & 0u));
    }
    corners[corner * 3u] = p.x;
    corners[corner * 3u + 1u] = p.y;
    corners[corner * 3u + 2u] = p.z;
    // The game's vertex work for the corner, done here once for all the rays that meet its
    // triangle: done for its three corners each time one did, it took a third of the trace's time.
    let o = transform(v);
    let at = rec.first_made + k * rec.made_words;
    for (var i = 0u; i < 4u; i++) {
        made[at + i] = o.color0[i];
        made[at + 4u + i] = o.color1[i];
    }
    let pm = v.mtx0.x;
    made[at + 8u] = dot(nrow(pm, 0u), v.normal);
    made[at + 9u] = dot(nrow(pm, 1u), v.normal);
    made[at + 10u] = dot(nrow(pm, 2u), v.normal);
    if ((rec.flags & 4u) != 0u) {
        // (Where it was in the picture before, for the motion the upscalers are given: found once
        // for the corner here, not for each ray that meets its triangle.)
        let was = clip_position_before(v.position, pm);
        made[at + rec.made_words - 3u] = was.x;
        made[at + rec.made_words - 2u] = was.y;
        made[at + rec.made_words - 1u] = was.w;
    }
    let count = min(sp_tgcount(), (rec.made_words - 14u) / 3u);
    for (var i = 0u; i < count; i++) {
        made[at + 11u + i * 3u] = gen[i].x;
        made[at + 12u + i * 3u] = gen[i].y;
        made[at + 13u + i * 3u] = gen[i].z;
    }
}

// ---------------------------------------------------------------------------------------------
// Surfaces.
// ---------------------------------------------------------------------------------------------

struct Surface {
    position: vec3<f32>,
    // Where the rays that leave it start (see `surface`): the place the game's normals make it
    // out to be, on a rounded model a little above its flat triangle.
    lifted: vec3<f32>,
    // How far from there the backs of its own model's triangles are passed (0 where it is not
    // lifted): see `shoot_off`. And the triangle's longest side.
    near: f32,
    size: f32,
    // The normal the game gives (unit length, on the side the ray came from), and the triangle's.
    normal: vec3<f32>,
    face: vec3<f32>,
    // The texture stages' result, 0-1 (when asked for: see `surface`), as the display signal.
    color: vec4<f32>,
    // The game's ambient light for it, in linear light.
    ambient: vec3<f32>,
    // Whether it is lit (else its colour is its own: it glows), and whether it is shiny (see
    // `cs_trace`), and how much: the colour of its specular channels' material, in linear light.
    lit: bool,
    shiny: bool,
    shine: vec3<f32>,
    // Whether it is glass (see `surface`): shiny, but it reflects what is around it, not the sky,
    // whose light the game gave it already.
    glass: bool,
    // Whether its corners, as the game gave them, look clockwise from where the ray came.
    clockwise: bool,
    // Whether it is seen from the side the game's normal points away from (`normal` is turned to
    // the ray's side).
    flipped: bool,
    // Whether it is seen through (thin: light from behind it comes through it).
    thin: bool,
    // Where it was in the picture before, in clip space (x, y and w), when known (`known`).
    before: vec3<f32>,
    known: bool,
    // Whether it is Mario's (see `PLAYER`).
    player: bool,
}

// The weights of a triangle's corners, as the game gave them, at barycentric place `bary` of the
// ray tracer's triangle (see `cs_scene`), of the draw being shaded.
fn corner_weights(bary: vec2<f32>) -> vec3<f32> {
    let w = vec3<f32>(1.0 - bary.x - bary.y, bary.x, bary.y);
    return select(w, w.xzy, turned());
}

// The colour of the draw being shaded (`use_record`) at corner weights `w` of its triangle
// `prim`, seen by a ray going `dir` whose cone is `width` wide there (for the textures' level of
// detail): its texture stages' result, 0-1, as the display's signal. (Only where the colour is
// wanted: a path's surfaces past its first are met for their light alone, and a ray's candidates
// for their alpha test.)
// What the texture coordinates of the triangle being shaded are made of (see `coordinate`): where
// its corners' words are, the weights of its corners, how many coordinates the draw makes, its
// area, the cone's width there and the slant its surface is seen at.
struct TriangleCoords {
    at: u32,
    stride: u32,
    w: vec3<f32>,
    count: u32,
    area: f32,
    width: f32,
    slant: f32,
}

var<private> coords_of: TriangleCoords;

// Texture coordinate `i` there. (Those not made are 0, 0, 1 at each corner, as the game's vertex
// stage leaves them: 0, 0 here, with no texels.) Found where a stage takes it: not kept for all
// eight, which a thread's registers had no room for.
fn coordinate(i: u32) -> vec2<f32> {
    if (i >= coords_of.count) {
        return vec2<f32>(0.0);
    }
    let b = coords_of.at + 11u + i * 3u;
    let s = coords_of.stride;
    let m0 = vec3<f32>(made[b], made[b + 1u], made[b + 2u]);
    let m1 = vec3<f32>(made[b + s], made[b + s + 1u], made[b + s + 2u]);
    let m2 = vec3<f32>(made[b + 2u * s], made[b + 2u * s + 1u], made[b + 2u * s + 2u]);
    return project(m0 * coords_of.w.x + m1 * coords_of.w.y + m2 * coords_of.w.z);
}

// How much of texture coordinate `i` the ray's cone takes in: the triangle's texels per unit of
// its area, times the cone's width, over the slant.
fn coordinate_step(i: u32) -> f32 {
    if (i >= coords_of.count) {
        return 0.0;
    }
    let b = coords_of.at + 11u + i * 3u;
    let s = coords_of.stride;
    let s0 = project(vec3<f32>(made[b], made[b + 1u], made[b + 2u]));
    let d1 = project(vec3<f32>(made[b + s], made[b + s + 1u], made[b + s + 2u])) - s0;
    let d2 = project(vec3<f32>(made[b + 2u * s], made[b + 2u * s + 1u], made[b + 2u * s + 2u])) - s0;
    let texels = abs(d1.x * d2.y - d1.y * d2.x);
    return coords_of.width * sqrt(texels / coords_of.area) / coords_of.slant;
}

fn stages_color(prim: u32, w: vec3<f32>, dir: vec3<f32>, width: f32) -> vec4<f32> {
    let colors = stages_setup(prim, w, dir, width);
    return vec4<f32>(stages_lean(colors[0], colors[1], true)) / 255.0;
}

// What the stages start from at the triangle's place `w` for a ray going `dir`: its two colours,
// as the rasteriser gives them (the stages' own colours are the draw's), and the triangle's
// texture coordinates left in `coords_of`.
fn stages_setup(prim: u32, w: vec3<f32>, dir: vec3<f32>, width: f32) -> array<vec4<f32>, 2> {
    // The triangle's corners (in the scene's order, which its area does not mind), and their
    // vertex work, which `cs_scene` did (in the draw's order, as `w` weighs them).
    var pos: array<vec3<f32>, 3>;
    var col0 = vec4<f32>(0.0);
    var col1 = vec4<f32>(0.0);
    let stride = rec.made_words;
    let at = rec.first_made + prim * 3u * stride;
    for (var j = 0u; j < 3u; j++) {
        let c = (rec.first_corner + prim * 3u + j) * 3u;
        pos[j] = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
        let b = at + j * stride;
        col0 += vec4<f32>(made[b], made[b + 1u], made[b + 2u], made[b + 3u]) * w[j];
        col1 += vec4<f32>(made[b + 4u], made[b + 5u], made[b + 6u], made[b + 7u]) * w[j];
    }
    // Texture coordinates there, and how much of each texture the ray's cone takes in: the
    // triangle's texels per unit of its area, over the cone's width. (Those not made are 0, 0, 1
    // at each corner, as the game's vertex stage leaves them: 0, 0 here, with no texels.)
    let cross_e = cross(pos[1] - pos[0], pos[2] - pos[0]);
    let area = length(cross_e);
    let slant = select(max(abs(dir.z), 0.25), max(abs(dot(cross_e, dir)) / area, 0.25), area > 0.0);
    coords_of = TriangleCoords(at, stride, w, min(sp_tgcount(), (stride - 14u) / 3u), max(area, 1e-20), width, slant);
    return array<vec4<f32>, 2>(col0, col1);
}

// The texture stages of the draw being shaded, run for the path tracer: `tev_combine` (uber.wgsl)
// as the games use it, in less code, and without the colour combiners where only the alpha is
// wanted (an alpha test). The result is `tev_combine`'s, 0-255 a channel. Not done here: the bump
// alpha, which no draw in the levels counted uses, and an alpha combiner that compares (it reads the
// colour combiners', which an alpha test leaves out: none was met, see PLAN.md). Written for a ray's few places, not the raster pass's many:
// `tev_combine` and its arrays, put in each place a ray meets a surface, took more registers
// than a thread has and more code than the processor's instruction cache holds, which was most
// of the card's time for a level of leaves.
// Whether one of the alpha combiner's inputs `aenv` is the texture's alpha.
fn lean_takes_texture(aenv: u32) -> bool {
    return ((aenv >> 13u) & 7u) == 4u || ((aenv >> 10u) & 7u) == 4u || ((aenv >> 7u) & 7u) == 4u || ((aenv >> 4u) & 7u) == 4u;
}

fn lean_konst(r: u32) -> vec4<i32> {
    let k = pc.extra + 16u + 4u * (r & 3u);
    return vec4<i32>(i32(word(k)), i32(word(k + 1u)), i32(word(k + 2u)), i32(word(k + 3u)));
}

fn lean_konst_color(sel: u32) -> vec3<i32> {
    if (sel < 8u) {
        return vec3<i32>(konst_fraction(sel));
    }
    if (sel < 12u) {
        return vec3<i32>(0);
    }
    if (sel < 16u) {
        return lean_konst(sel - 12u).rgb;
    }
    var k = lean_konst(sel);
    return vec3<i32>(k[(sel - 16u) / 4u]);
}

fn lean_konst_alpha(sel: u32) -> i32 {
    if (sel < 8u) {
        return konst_fraction(sel);
    }
    if (sel < 16u) {
        return 0;
    }
    var k = lean_konst(sel);
    return k[(sel - 16u) / 4u];
}

// What the colour registers PREV, C0, C1, C2 hold, and the offsets of the indirect lookups.
struct LeanState {
    r0: vec4<i32>,
    r1: vec4<i32>,
    r2: vec4<i32>,
    r3: vec4<i32>,
    i0: vec3<i32>,
    i1: vec3<i32>,
    i2: vec3<i32>,
    i3: vec3<i32>,
}

fn lean_reg(l: LeanState, n: u32) -> vec4<i32> {
    switch n {
        case 0u: { return l.r0; }
        case 1u: { return l.r1; }
        case 2u: { return l.r2; }
        default: { return l.r3; }
    }
}

fn lean_ind(l: LeanState, n: u32) -> vec3<i32> {
    switch n {
        case 0u: { return l.i0; }
        case 1u: { return l.i1; }
        case 2u: { return l.i2; }
        default: { return l.i3; }
    }
}

fn lean_color_input(l: LeanState, sel: u32, tex: vec4<i32>, ras: vec4<i32>, kc: vec3<i32>) -> vec3<i32> {
    switch sel {
        case 0u, 2u, 4u, 6u: { return lean_reg(l, sel / 2u).rgb; }
        case 1u, 3u, 5u, 7u: { return vec3<i32>(lean_reg(l, sel / 2u).a); }
        case 8u: { return tex.rgb; }
        case 9u: { return vec3<i32>(tex.a); }
        case 10u: { return ras.rgb; }
        case 11u: { return vec3<i32>(ras.a); }
        case 12u: { return vec3<i32>(255); }
        case 13u: { return vec3<i32>(128); }
        case 14u: { return kc; }
        default: { return vec3<i32>(0); }
    }
}

fn lean_alpha_input(l: LeanState, sel: u32, tex: vec4<i32>, ras: vec4<i32>, ka: i32) -> i32 {
    switch sel {
        case 0u, 1u, 2u, 3u: { return lean_reg(l, sel).a; }
        case 4u: { return tex.a; }
        case 5u: { return ras.a; }
        case 6u: { return ka; }
        default: { return 0; }
    }
}

fn stages_lean(color0: vec4<f32>, color1: vec4<f32>, want_color: bool) -> vec4<i32> {
    let genmode = sp_genmode();
    let stages = ((genmode >> 10u) & 15u) + 1u;
    let n_coords = genmode & 15u;
    let ind_n = (genmode >> 16u) & 7u;
    let ex = pc.extra;
    var l: LeanState;
    l.r0 = vec4<i32>(i32(word(ex)), i32(word(ex + 1u)), i32(word(ex + 2u)), i32(word(ex + 3u)));
    l.r1 = vec4<i32>(i32(word(ex + 4u)), i32(word(ex + 5u)), i32(word(ex + 6u)), i32(word(ex + 7u)));
    l.r2 = vec4<i32>(i32(word(ex + 8u)), i32(word(ex + 9u)), i32(word(ex + 10u)), i32(word(ex + 11u)));
    l.r3 = vec4<i32>(i32(word(ex + 12u)), i32(word(ex + 13u)), i32(word(ex + 14u)), i32(word(ex + 15u)));
    let c0 = vec4<i32>(round(clamp(color0, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    let c1 = vec4<i32>(round(clamp(color1, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    // The indirect lookups, each a texture's alpha, blue and green at a coordinate: what stages
    // offset their own coordinates by.
    for (var i = 0u; i < min(ind_n, 4u); i++) {
        let iref = sp_indorder() >> (6u * i);
        let map = iref & 7u;
        var tc = (iref >> 3u) & 7u;
        if (tc >= n_coords) {
            tc = 0u;
        }
        let sc = bpr(0x25u + i / 2u) >> (8u * (i & 1u));
        let shift = vec2<u32>(sc & 15u, (sc >> 4u) & 15u);
        let size = map_size(map);
        let fixed = fixed_coord(coordinate(tc), tc) >> shift;
        let k = coord_scale(tc) / (size * vec2<f32>(vec2<u32>(1u) << shift));
        let step = coordinate_step(tc);
        let t = vec4<i32>(round(sample_map(map, vec2<f32>(fixed) / (128.0 * size), vec2<f32>(step, 0.0) * k, vec2<f32>(0.0, step) * k) * 255.0));
        let v = vec3<i32>(t.a, t.b, t.g);
        if (i == 0u) {
            l.i0 = v;
        } else if (i == 1u) {
            l.i1 = v;
        } else if (i == 2u) {
            l.i2 = v;
        } else {
            l.i3 = v;
        }
    }
    var tevcoord = vec2<i32>(0);
    var last_color = 0u;
    var last_alpha = 0u;
    for (var i = 0u; i < stages; i++) {
        let order = (sp_order(i / 2u) >> (12u * (i & 1u))) & 0xFFFu;
        let cenv = sp_cenv(i);
        let aenv = sp_aenv(i);
        let ksel = sp_ksel(i / 2u);
        let chan = (order >> 7u) & 7u;
        let tci = (order >> 3u) & 7u;
        // Indirect texturing: this stage's coordinate, offset by an indirect lookup (as in `tev_stage`).
        let icmd = sp_icmd(i);
        let indirect = (icmd & 0x17FE00u) != 0u;
        let fixed = fixed_coord(coordinate(tci), tci);
        if (indirect) {
            let bt = icmd & 3u;
            let ifmt = (icmd >> 2u) & 3u;
            var trans = vec2<i32>(0);
            let mid = (icmd >> 9u) & 15u;
            if (bt < ind_n && (mid & 3u) != 0u) {
                var off = lean_ind(l, bt) >> vec3<u32>(select(2u + ifmt, 0u, ifmt == 0u));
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
        if (n_coords == 0u) {
            // With no texture coordinates the texture input reads black (as Dolphin has it).
            tex = vec4<i32>(0);
        } else if (((order >> 6u) & 1u) != 0u && (want_color || lean_takes_texture(aenv))) {
            let map = order & 7u;
            let step = coordinate_step(tci);
            var uv = coordinate(tci);
            var dx = vec2<f32>(step, 0.0);
            var dy = vec2<f32>(0.0, step);
            if (indirect) {
                // Level of detail from the coordinate before the offset.
                let size = map_size(map);
                let k = coord_scale(tci) / size;
                uv = vec2<f32>(tevcoord) / (128.0 * size);
                dx *= k;
                dy *= k;
            }
            tex = swap(vec4<i32>(round(sample_map(map, uv, dx, dy) * 255.0)), (aenv >> 2u) & 3u);
        }
        var ras = vec4<i32>(0);
        if (chan == 0u) {
            ras = c0;
        } else if (chan == 1u) {
            ras = c1;
        }
        ras = swap(ras, aenv & 3u);
        let ka = lean_konst_alpha((ksel >> (9u + 10u * (i & 1u))) & 31u);
        let aa = lean_alpha_input(l, (aenv >> 13u) & 7u, tex, ras, ka);
        let ab = lean_alpha_input(l, (aenv >> 10u) & 7u, tex, ras, ka);
        let ac = lean_alpha_input(l, (aenv >> 7u) & 7u, tex, ras, ka);
        let ad = lean_alpha_input(l, (aenv >> 4u) & 7u, tex, ras, ka);
        var ca = vec3<i32>(0);
        var cb = vec3<i32>(0);
        var cc = vec3<i32>(0);
        var cd = vec3<i32>(0);
        if (want_color) {
            let kc = lean_konst_color((ksel >> (4u + 10u * (i & 1u))) & 31u);
            ca = lean_color_input(l, (cenv >> 12u) & 15u, tex, ras, kc);
            cb = lean_color_input(l, (cenv >> 8u) & 15u, tex, ras, kc);
            cc = lean_color_input(l, (cenv >> 4u) & 15u, tex, ras, kc);
            cd = lean_color_input(l, cenv & 15u, tex, ras, kc);
        }
        let ar = tev_op(vec4<i32>(aa & 255), vec4<i32>(ab & 255), vec4<i32>(ac & 255), vec4<i32>(ad), aenv, ca, cb);
        last_color = (cenv >> 22u) & 3u;
        last_alpha = (aenv >> 22u) & 3u;
        if (want_color) {
            let m = vec3<i32>(255);
            let cr = tev_op(vec4<i32>(ca & m, 0), vec4<i32>(cb & m, 0), vec4<i32>(cc & m, 0), vec4<i32>(cd, 0), cenv, ca, cb);
            let rgb = cr.rgb;
            switch last_color {
                case 0u: { l.r0 = vec4<i32>(rgb, l.r0.a); }
                case 1u: { l.r1 = vec4<i32>(rgb, l.r1.a); }
                case 2u: { l.r2 = vec4<i32>(rgb, l.r2.a); }
                default: { l.r3 = vec4<i32>(rgb, l.r3.a); }
            }
        }
        switch last_alpha {
            case 0u: { l.r0.a = ar.x; }
            case 1u: { l.r1.a = ar.x; }
            case 2u: { l.r2.a = ar.x; }
            default: { l.r3.a = ar.x; }
        }
    }
    return vec4<i32>(lean_reg(l, last_color).rgb, lean_reg(l, last_alpha).a) & vec4<i32>(255);
}

// The surface of triangle `prim` of draw `r` at barycentric place `bary`, hit by a ray going
// `dir` whose cone is `width` wide there (for the textures' level of detail). Its colour only
// with `with_color`, which runs the texture stages. Leaves `pc` and the units with the draw's.
fn surface(r: u32, prim: u32, bary: vec2<f32>, dir: vec3<f32>, width: f32, with_color: bool) -> Surface {
    use_record(r);
    let w = corner_weights(bary);
    // Its lighting channels: whether it is lit, and whether the ambient light or a specular
    // channel's material is the vertices' colour (see below).
    let ctrl0 = sp_chan(0u);
    let ctrl1 = sp_chan(1u);
    let lit = chan_has_lights(ctrl0) || chan_has_lights(ctrl1);
    let k = select(1u, 0u, chan_has_lights(ctrl0) || !lit);
    let shines_by_vertex = ((ctrl0 & 3u) == 3u && ((ctrl0 >> 9u) & 3u) == 1u) || ((ctrl1 & 3u) == 3u && ((ctrl1 >> 9u) & 3u) == 1u);
    let raw = (sp_chan(k) & 64u) != 0u || shines_by_vertex;
    // The corners: where they are and their normals as `cs_scene` made them (in the draw's order,
    // as `w` weighs them; the scene's has two swapped where `turned`), and the vertices themselves
    // only where their colours are wanted, or where the surface was in the picture before.
    var pos: array<vec3<f32>, 3>;
    var nrm: array<vec3<f32>, 3>;
    var raw0: array<vec4<f32>, 3>;
    var raw1: array<vec4<f32>, 3>;
    var before: array<vec3<f32>, 3>;
    let known = (rec.flags & 4u) != 0u && wants_before;
    let stride = rec.made_words;
    for (var j = 0u; j < 3u; j++) {
        let c = (rec.first_corner + prim * 3u + select(j, 3u - j, turned() && j != 0u)) * 3u;
        pos[j] = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
        let b = rec.first_made + (prim * 3u + j) * stride + 8u;
        nrm[j] = vec3<f32>(made[b], made[b + 1u], made[b + 2u]);
        if (raw) {
            let v = corner_vertex(prim * 3u + j);
            raw0[j] = v.color0;
            raw1[j] = v.color1;
        }
        if (known) {
            // (Made by `cs_scene`, last of the corner's words.)
            let w = b - 8u + stride - 3u;
            before[j] = vec3<f32>(made[w], made[w + 1u], made[w + 2u]);
        }
    }
    var s: Surface;
    s.thin = (rec.flags & 16u) != 0u;
    s.player = (rec.flags & PLAYER) != 0u;
    s.position = pos[0] * w.x + pos[1] * w.y + pos[2] * w.z;
    s.known = known;
    s.before = before[0] * w.x + before[1] * w.y + before[2] * w.z;
    let e1 = pos[1] - pos[0];
    let e2 = pos[2] - pos[0];
    let cross_e = cross(e1, e2);
    let area = length(cross_e);
    s.face = select(vec3<f32>(0.0, 0.0, 1.0), cross_e / area, area > 0.0);
    s.clockwise = dot(s.face, dir) > 0.0;
    if (s.clockwise) {
        s.face = -s.face;
    }
    let n = nrm[0] * w.x + nrm[1] * w.y + nrm[2] * w.z;
    s.normal = select(s.face, normalize(n), dot(n, n) > 1e-12);
    s.flipped = dot(s.normal, s.face) < 0.0;
    if (s.flipped) {
        s.normal = -s.normal;
    }
    // Rays leave from where the normals at the triangle's corners make the surface out to be (J.
    // Hanika, "Hacking the Shadow Terminator", Ray Tracing Gems II): the place is moved up onto
    // the plane each corner's normal stands on, where it is below it, by each corner's share. A
    // rounded model of few triangles is drawn smooth by those normals, but the rays from its flat
    // triangles met the triangles next to them where it turns from the light: its triangles came
    // out in dark blocks there (Mario's face on the title screen). It moves no more than a third
    // of the triangle's longest side, and not by a corner whose normal faces away from it.
    s.lifted = s.position;
    s.size = sqrt(max(dot(e1, e1), max(dot(e2, e2), dot(e2 - e1, e2 - e1))));
    s.near = 0.0;
    if (dot(n, n) > 1e-12) {
        let side = select(1.0, -1.0, dot(n, s.face) < 0.0);
        for (var j = 0u; j < 3u; j++) {
            let len = length(nrm[j]);
            if (len > 0.0) {
                let nj = nrm[j] * (side / len);
                if (dot(nj, s.face) > 0.0) {
                    s.lifted -= w[j] * min(dot(s.position - pos[j], nj), 0.0) * nj;
                }
            }
        }
        let most = s.size / 3.0;
        let lift = s.lifted - s.position;
        let far = length(lift);
        if (far > most) {
            s.lifted = s.position + lift * (most / far);
        }
        if (far > 0.0) {
            s.near = 2.0 * s.size;
        }
    }

    s.lit = lit;
    // (The ambient light of the channel the lights light: see `direct_light`.)
    var amb = rgba(xr(0x0Au + k));
    if ((sp_chan(k) & 64u) != 0u) {
        amb = raw0[0] * w.x + raw0[1] * w.y + raw0[2] * w.z;
        if (k == 1u) {
            amb = raw1[0] * w.x + raw1[1] * w.y + raw1[2] * w.z;
        }
    }
    s.ambient = to_linear(amb.rgb);
    // Shiny: lit with a specular channel, as much as the game's highlights are (their colour is
    // the channel's material colour, of the register or the vertex, times its lights': the
    // brightest's here). (Not what
    // is textured by the direction it faces: that is the game's own reflection, drawn from a
    // picture, or a lighting ramp. Reflecting the scene as well, the levels' grass came out a
    // quarter brighter than the game draws it, and grey stone bluer. Nor fully what the game
    // gives a faint highlight: Sky Station's grass, seen from low down, came out a fifth
    // brighter and paler, mostly the sky.)
    for (var c = 0u; c < 2u; c++) {
        let ctrl = select(ctrl0, ctrl1, c == 1u);
        if ((ctrl & 2u) != 0u && ((ctrl >> 9u) & 3u) == 1u) {
            var m = rgba(xr(0x0Cu + c));
            if ((ctrl & 1u) != 0u) {
                m = select(raw0[0] * w.x + raw0[1] * w.y + raw0[2] * w.z, raw1[0] * w.x + raw1[1] * w.y + raw1[2] * w.z, c == 1u);
            }
            var brightest = vec3<f32>(0.0);
            let mask = ((ctrl >> 2u) & 15u) | (((ctrl >> 11u) & 15u) << 4u);
            for (var i = 0u; i < 8u; i++) {
                if ((mask & (1u << i)) != 0u) {
                    brightest = max(brightest, to_linear(rgba(word(pc.lights + i * 16u + 3u)).rgb));
                }
            }
            s.shine += to_linear(m.rgb) * brightest;
        }
    }
    s.shine = min(s.shine, vec3<f32>(1.0));
    s.shiny = any(s.shine > vec3<f32>(0.5 / 255.0));

    if (with_color) {
        s.color = stages_color(prim, w, dir, width);
        // Glass: solid, but blended by its alpha (bit 9), less than whole there. It reflects
        // as much as a smooth surface does (see `fresnel`).
        if ((rec.flags & 512u) != 0u && s.color.a < 0.95) {
            s.shine = vec3<f32>(1.0);
            s.shiny = true;
            s.glass = true;
        }
    }
    return s;
}

// What a surface is made of where a ray meets it, beside its colour (see `material_at`).
struct Material {
    // Whether the HD pack tells anything of it (bit 24 of its record's second material word):
    // else it is as the game has it (see `Surface::shiny`), and the rest here is a plain surface's.
    told: bool,
    // Which way its relief faces there (unit length, on the side the ray came from): its normal
    // map's, or the game's normal where it has none.
    normal: vec3<f32>,
    // How rough it is, 0 (a mirror) to 1 (chalk), and how much of a metal, 0 to 1.
    roughness: f32,
    metallic: f32,
    // How much of the light from around its hollows keep, 0-1, and how much of its colour there
    // is light of its own, 0-1.
    hollows: f32,
    light: f32,
    // Its own colour there (the display's signal): its texture's, with nothing of the game's
    // lights or of the vertices' colours in it. What a metal reflects is this colour's. Grey
    // where the draw has no one texture its colour is from.
    base: vec3<f32>,
}

// How little a surface's relief may face a ray that met the surface: turned further away, it is
// bent back this far towards the ray (a normal that faces away from what sees it gives light
// from behind the surface).
const LEAST_FACING: f32 = 0.05;

// The roughness of what the game itself lights with highlights (a specular channel: see
// `Surface::shiny`) at most, whatever its texture is taken for: the game says it shines.
const SHINY_ROUGHNESS: f32 = 0.4;

// A surface no rougher than the first reflects what is around it as a mirror does, more or less
// blurred, and a metal that smooth has no other look (see `mirrors`); from the second on a
// surface reflects in all directions, as its diffuse light does already: no ray is sent for it,
// and a metal that rough keeps its colour as the game lights it. (The game gives much of a
// level a faint highlight, grass too, which makes it somewhat less rough than its texture is
// taken for: with rays for all of that, two fifths of a picture were traced for a hundredth of
// the light around, a fifth of the pass.)
const MIRRORS_TO: f32 = 0.45;
const MIRRORS_NOT_FROM: f32 = 0.62;

// The least a surface reflects of the light around it for its reflection to be traced (see
// `cs_bounce`): a hundredth.
const REFLECTS_LEAST: f32 = 0.01;

// How much a surface of roughness `roughness` reflects what is around it as a mirror would: see
// `MIRRORS_TO`.
fn mirrors(roughness: f32) -> f32 {
    return 1.0 - smoothstep(MIRRORS_TO, MIRRORS_NOT_FROM, roughness);
}

// What a surface that reflects `head_on` of the light coming straight at it, of roughness
// `roughness`, reflects of the light from all around it, seen at cosine `facing` to its normal:
// the GGX reflectance summed over the directions (B. Karis, "Physically Based Shading on
// Mobile", 2014: a fit to it).
fn reflects_of_around(head_on: vec3<f32>, roughness: f32, facing: f32) -> vec3<f32> {
    let ab = around_terms(roughness, facing);
    return clamp((head_on * ab.x + ab.y) * many_bounces(head_on, ab), vec3<f32>(0.0), vec3<f32>(1.0));
}

// The fit's two terms: what the surface reflects is what it reflects head on times the first,
// and the second.
fn around_terms(roughness: f32, facing: f32) -> vec2<f32> {
    let r = roughness * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * facing)) * r.x + r.y;
    return vec2<f32>(-1.04, 1.04) * a + r.zw;
}

// How much more light a rough surface reflects than its microfacets reflecting it once each give:
// what one reflects onto another, and that onto another, leaves the surface in the end, none of
// it lost (a white surface's two terms add up to what one bounce keeps). As much more as a
// surface reflects head on: a rough metal is a fifth to a half brighter by it, a rough stone a
// few hundredths, anything polished next to nothing (C. Kulla and A. Conty, "Revisiting
// Physically Based Shading at Imageworks", 2017; E. Turquin, "Practical multiple scattering
// compensation for microfacet models", 2019).
fn many_bounces(head_on: vec3<f32>, terms: vec2<f32>) -> vec3<f32> {
    let kept = clamp(terms.x + terms.y, 0.05, 1.0);
    return vec3<f32>(1.0) + head_on * (1.0 / kept - 1.0);
}

// How much of a surface's reflection of the light around it its hollows keep (`Material::hollows`,
// how much of the light from around reaches it): what a crack or the gap between two bricks
// reflects comes from the crack's sides, not from the open, and is the less the rougher the
// surface and the more it faces the hollow's way out (S. Lagarde and C. de Rousiers, "Moving
// Frostbite to Physically Based Rendering", 2014).
fn hollows_keep(facing: f32, hollows: f32, roughness: f32) -> f32 {
    return clamp(pow(facing + hollows, exp2(-16.0 * roughness - 1.0)) - 1.0 + hollows, 0.0, 1.0);
}

// What the diffuse light of a surface made of `m`, seen at cosine `facing`, keeps: what it
// reflects is not there to be scattered. A metal smooth enough to mirror has none; a rougher one
// keeps the game's diffuse light, which stands for its reflection of light from all round (that
// of a rough metal is much its colour), with its highlights. A stone, by as much as it reflects:
// a twentieth head on, a fifth or more at a grazing angle (see `cs_bounce` for what it reflects
// that is not a mirror's).
fn diffuse_keeps(m: Material, facing: f32) -> f32 {
    let mirror = mirrors(m.roughness);
    return (1.0 - m.metallic * mirror) * (1.0 - (1.0 - m.metallic * (1.0 - mirror)) * reflects_of_around(vec3<f32>(0.04), m.roughness, facing).x);
}

// What a material reflects of the light coming straight at it: a metal its own colour, anything
// else a twenty-fifth of the light, uncoloured (glass, water, plastic, stone, skin: all within a
// little of it).
fn head_on_of(m: Material) -> vec3<f32> {
    return mix(vec3<f32>(0.04), m.base, m.metallic);
}

// The texture coordinate `coordinate` of the draw being shaded at corner `corner` (in the draw's
// order) of its triangle `prim`, as `cs_scene` made it, before its division.
fn made_coordinate(prim: u32, corner: u32, coordinate: u32) -> vec3<f32> {
    let b = rec.first_made + (prim * 3u + corner) * rec.made_words + 11u + coordinate * 3u;
    return vec3<f32>(made[b], made[b + 1u], made[b + 2u]);
}

// What the surface `s` of the draw being shaded (`use_record`: call this before anything else is
// shaded) is made of at barycentric place `bary` of its triangle `prim`, met by a ray going `dir`
// whose cone is `width` wide there: its record's numbers and, where it has them, its maps (see
// `sb4_hd::materials`), read by the texture coordinate its colour's texture is read by.
//
// A normal map says which way the relief faces in the frame its texture lies in: x along the
// way u grows over the surface, y along v. The game's vertices have no such frame, so it is
// made from the triangle: the two ways its corners' places change with their texture
// coordinates (whichever way round the texture is laid, mirrored too), made square to the game's
// normal. Seen from behind, the relief is the other way out. Where the texture is laid mirrored
// as it repeats, every other tile's relief leans the other way.
fn material_at(s: Surface, prim: u32, bary: vec2<f32>, dir: vec3<f32>, width: f32) -> Material {
    var m: Material;
    let has = rec.material[1];
    // (Not where the debug value 524288 leaves the materials out, to time them in one run beside
    // the same frames with them: see `SB4_PT_CYCLE`.)
    m.told = (has & 0x1000000u) != 0u && ((trace.flags >> 8u) & 32768u) == 0u;
    m.normal = s.normal;
    m.roughness = f32(rec.material[2] & 255u) / 255.0;
    m.metallic = f32((rec.material[2] >> 8u) & 255u) / 255.0;
    m.hollows = 1.0;
    m.light = 0.0;
    m.base = vec3<f32>(0.6);
    if (!m.told) {
        return m;
    }
    // (What the game lights with highlights is no rougher than that says.)
    let shiny = select(1.0, mix(1.0, SHINY_ROUGHNESS, clamp(2.0 * luminance(s.shine), 0.0, 1.0)), s.shiny);
    m.roughness = min(m.roughness, shiny);
    let coordinate = (has >> 16u) & 15u;
    if ((has & 0x800000u) == 0u || coordinate >= (rec.made_words - 14u) / 3u) {
        return m;
    }
    // The triangle's corners in the draw's order, as `w` weighs them, and the coordinate at each.
    let w = corner_weights(bary);
    var pos: array<vec3<f32>, 3>;
    var uv: array<vec2<f32>, 3>;
    var here = vec3<f32>(0.0);
    for (var j = 0u; j < 3u; j++) {
        let c = (rec.first_corner + prim * 3u + select(j, 3u - j, turned() && j != 0u)) * 3u;
        pos[j] = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
        let made_here = made_coordinate(prim, j, coordinate);
        uv[j] = project(made_here);
        here += made_here * w[j];
    }
    let at = project(here);
    let e1 = pos[1] - pos[0];
    let e2 = pos[2] - pos[0];
    let d1 = uv[1] - uv[0];
    let d2 = uv[2] - uv[0];
    // (The texture's area on the triangle, less than none where it is laid the other way round.)
    let laid = d1.x * d2.y - d1.y * d2.x;
    let area = length(cross(e1, e2));
    // How much of the maps the ray's cone takes in, as `stages_color` has it for the textures.
    let grain = width * sqrt(abs(laid) / max(area, 1e-20)) / max(abs(dot(s.face, dir)), 0.25);
    let smp = has & 0xFFFFu;
    let material_map = rec.material[0] >> 16u;
    if (material_map != 0u && (has & 0x4000000u) != 0u) {
        let t = textureSampleGrad(textures[material_map], samplers[smp], at, vec2<f32>(grain, 0.0), vec2<f32>(0.0, grain));
        m.roughness = min(t.r, shiny);
        m.metallic = t.g;
        m.hollows = t.b;
        m.light = select(0.0, 1.0 - t.a, (has & 0x20000000u) != 0u);
    }
    if (m.metallic > 0.02 || m.light > 0.0) {
        let unit = (has >> 20u) & 7u;
        m.base = textureSampleGrad(textures[unit_tex_of(unit)], samplers[unit_smp_of(unit)], at, vec2<f32>(grain, 0.0), vec2<f32>(0.0, grain)).rgb;
    }
    let normal_map = rec.material[0] & 0xFFFFu;
    if (normal_map != 0u && (has & 0x2000000u) != 0u && abs(laid) > 1e-12 && area > 0.0) {
        var lean = textureSampleGrad(textures[normal_map], samplers[smp], at, vec2<f32>(grain, 0.0), vec2<f32>(0.0, grain)).rg * 2.0 - 1.0;
        if ((has & 0x8000000u) != 0u && (i32(floor(at.x)) & 1) != 0) {
            lean.x = -lean.x;
        }
        if ((has & 0x10000000u) != 0u && (i32(floor(at.y)) & 1) != 0) {
            lean.y = -lean.y;
        }
        if (s.flipped) {
            lean = -lean;
        }
        let n = s.normal;
        let along = (e1 * d2.y - e2 * d1.y) / laid;
        let down = (e2 * d1.x - e1 * d2.x) / laid;
        let tu = along - n * dot(n, along);
        let tv = down - n * dot(n, down);
        if (dot(tu, tu) > 0.0 && dot(tv, tv) > 0.0) {
            var mapped = normalize(normalize(tu) * lean.x + normalize(tv) * lean.y + n * sqrt(max(1.0 - dot(lean, lean), 0.0)));
            let facing = dot(mapped, -dir);
            if (facing < LEAST_FACING) {
                mapped = normalize(mapped - dir * (LEAST_FACING - facing));
            }
            m.normal = mapped;
        }
    }
    return m;
}

// How much of the colour of the draw being shaded is light of its own at barycentric place `bary`
// of its triangle `prim`, 0-1, by its material map (see `material_at`): for the paths that meet
// it, whose cone is wide (a level of the map that is a few texels across).
fn texel_light(prim: u32, bary: vec2<f32>) -> f32 {
    let has = rec.material[1];
    let coordinate = (has >> 16u) & 15u;
    let map = rec.material[0] >> 16u;
    if ((has & 0x24800000u) != 0x24800000u || map == 0u || coordinate >= (rec.made_words - 14u) / 3u) {
        return 0.0;
    }
    let w = corner_weights(bary);
    let here = made_coordinate(prim, 0u, coordinate) * w.x + made_coordinate(prim, 1u, coordinate) * w.y + made_coordinate(prim, 2u, coordinate) * w.z;
    return 1.0 - textureSampleLevel(textures[map], samplers[has & 0xFFFFu], project(here), 2.0).a;
}

// The microfacet a ray is reflected by on a surface of GGX roughness `alpha` (its roughness
// squared) seen from `view`, in the frame its normal is z in: one of those seen from there,
// picked by `by` as much as each is seen (E. Heitz, "Sampling the GGX Distribution of Visible
// Normals", JCGT 2018). Rays reflected by them carry, on the whole, what `reflects_of_around`
// says the surface reflects.
fn seen_facet(view: vec3<f32>, alpha: f32, by: vec2<f32>) -> vec3<f32> {
    let stretched = normalize(vec3<f32>(alpha * view.x, alpha * view.y, view.z));
    let across2 = stretched.x * stretched.x + stretched.y * stretched.y;
    let t1 = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(-stretched.y, stretched.x, 0.0) * inverseSqrt(max(across2, 1e-20)), across2 > 1e-12);
    let t2 = cross(stretched, t1);
    let r = sqrt(by.x);
    let phi = 6.2831853 * by.y;
    let p1 = r * cos(phi);
    let half_way = 0.5 * (1.0 + stretched.z);
    let p2 = (1.0 - half_way) * sqrt(max(1.0 - p1 * p1, 0.0)) + half_way * r * sin(phi);
    let facet = p1 * t1 + p2 * t2 + sqrt(max(1.0 - p1 * p1 - p2 * p2, 0.0)) * stretched;
    return normalize(vec3<f32>(alpha * facet.x, alpha * facet.y, max(facet.z, 1e-6)));
}

// The least GGX roughness (roughness squared) a highlight is worked out with: the lights are not
// points (the sun is half a degree across, and the shadows' edges are as soft as a wider one's:
// see `direct_light`), and a mirror's highlight of a point is one pixel of any brightness.
const LEAST_ALPHA: f32 = 0.03;

// The highlight a light gives a surface of GGX roughness `alpha` whose relief faces `n`, seen
// from `v`, the light towards `l`: how much of the light it reflects that way, times pi, by the
// GGX distribution of microfacets with Smith's shadowing of them (the two ways together, as E.
// Heitz 2014 has it) and Schlick's Fresnel term from `head_on`, and by how the light falls on
// it. (A light's colour here is what a white matt surface facing it gives back, so the light
// that falls on that surface is pi times it: hence the pi.)
fn highlight_of(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, alpha: f32, head_on: vec3<f32>) -> vec3<f32> {
    let nl = dot(n, l);
    if (nl <= 0.0) {
        return vec3<f32>(0.0);
    }
    let a = max(alpha, LEAST_ALPHA);
    let a2 = a * a;
    let h = normalize(v + l);
    let nv = max(dot(n, v), LEAST_FACING);
    let nh = max(dot(n, h), 0.0);
    let spread = nh * nh * (a2 - 1.0) + 1.0;
    let facets = a2 / (3.14159265 * spread * spread);
    let seen = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2));
    let grazing = pow(1.0 - clamp(dot(v, h), 0.0, 1.0), 5.0);
    // (With the light reflected from facet to facet: see `many_bounces`.)
    let more = many_bounces(head_on, around_terms(sqrt(a), nv));
    return 3.14159265 * facets * seen * nl * (head_on + (vec3<f32>(1.0) - head_on) * grazing) * more;
}

// How many places on a draw `cs_material` looks at.
const MATERIAL_TRIES: u32 = 64u;
// The light a surface that gives light of its own gives, as a multiple of the colour it shows: as
// bright as it is seen to be. (At half as much again, what stood by lava was lit past white, where
// the picture is cut, and turned from orange to yellow; lava was dimmer than what it lit.)
const EMIT_GAIN: f32 = 1.0;
// How far from a surface, on either side, a glow the game draws over it is taken for lying on it:
// half a triangle's size there, between these (in the game's units: Mario is some 150 tall).
const LAYER_LEAST: f32 = 4.0;
const LAYER_MOST: f32 = 32.0;
// What `emits` holds this picture for a glow of the game's that lies on a surface that gives light
// of its own (see `cs_material`): no part of a light that a surface gives.
fn glow_mark() -> f32 {
    // (A whole number a float holds exactly, never one a surface's own share is, 0 to 1.)
    return f32(trace.frame % 8000000u + 2u);
}

// How much a surface gives light of its own, by the colour it shows on the whole (the display's
// signal, see `cs_material`), 0-1: red to orange with no blue to speak of, as lava and embers are
// all over. What is only lit has some: a thing painted orange a tenth of its red in blue (the legs
// of a lava level's platforms), wood and sand a quarter, lava and its pillars a hundredth or none.
// Not by its green, which a surface's pixels are told by (`glows_by_color`): a sea of lava is a
// red with a fiftieth of it in green on the whole, or a tenth, as its layers move, and it was told
// to glow in one picture and not in the next.
fn glows_on_the_whole(c: vec3<f32>) -> f32 {
    let green = c.g / max(c.r, 1e-3);
    let blue = c.b / max(c.r, 1e-3);
    return smoothstep(0.3, 0.5, c.r) * (1.0 - smoothstep(0.03, 0.08, blue)) * (1.0 - smoothstep(0.88, 0.98, green));
}

// Adds `v` to the float whose bits word `i` of `gathered` holds: the threads of a draw's places
// add to the same words at once.
fn gather_in(i: u32, v: f32) {
    var before = atomicLoad(&gathered[i]);
    for (var tries = 0u; tries < 4096u; tries++) {
        let swapped = atomicCompareExchangeWeak(&gathered[i], before, bitcast<u32>(bitcast<f32>(before) + v));
        if (swapped.exchanged) {
            break;
        }
        before = swapped.old_value;
    }
}

// The colour draw `r` shows on the whole and its own without the game's glows on it, by what
// `cs_material` added up; nothing where it looked at none of it.
fn gathered_colors(r: u32) -> array<vec3<f32>, 2> {
    let at = r * 8u;
    let total = bitcast<f32>(atomicLoad(&gathered[at + 6u]));
    var out: array<vec3<f32>, 2>;
    if (total > 0.0) {
        out[0] = vec3<f32>(bitcast<f32>(atomicLoad(&gathered[at])), bitcast<f32>(atomicLoad(&gathered[at + 1u])), bitcast<f32>(atomicLoad(&gathered[at + 2u]))) / total;
        out[1] = vec3<f32>(bitcast<f32>(atomicLoad(&gathered[at + 3u])), bitcast<f32>(atomicLoad(&gathered[at + 4u])), bitcast<f32>(atomicLoad(&gathered[at + 5u]))) / total;
    }
    return out;
}

// Which of the scene's draws give light of their own (`emits`), once a picture: lava, embers.
// Three things say so together. The game does not light such a surface. Its
// textures move over it (bit 11 of its flags): it flows. And the colour it shows, taken over all
// of it, is one that only what glows has (see `glows_on_the_whole`): the colour at a number of
// places spread over its triangles, on average, where its alpha test does not cut it out. The
// colour it shows is its own texture stages' with the game's glows that lie on it added (those
// within reach of it, see `LAYER_LEAST`): lava is a crust with the glowing part drawn over it, and
// is not told by the crust alone. (Each as it is seen from close by, its textures' largest levels:
// from their smallest, the colour each has on average, the stages made lava's glow a pale yellow,
// the sum of its layers where each is bright in few places, and it was not told from sand.)
//
// By its colour alone a platform painted yellow, a red plant and a tower of orange wood gave light
// too, in the levels they stand in. Told pixel by pixel, by each pixel's own colour, as the raster
// pass does (`traced_light`), the bright parts of lava were not shaded and the darker red between
// them was: what stood over lava cast its shadow on it, in patches. A surface that glows is not
// shaded anywhere, and all of it gives light: nothing takes light from it by standing between it
// and a light.
//
// The glows that lie on a surface told to give light are marked (`glow_mark`): their light is in
// the colour that surface gives, and `glow_light_to` leaves them out, or it would be counted twice.
//
// In two passes. `cs_material`: a group of threads a draw, a place on it each, which add what
// they find to `gathered` (emptied before); `cs_material_end`: a thread a draw, which makes
// `emits` of it. (A thread a draw looking at its places one after another took as long as the
// slowest draw's sixty-four places in a row: half a millisecond of the card every picture, in
// any level with a surface whose textures move.)
@compute @workgroup_size(64)
fn cs_material(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) i: u32) {
    let r = group.x;
    if (r >= trace.records) {
        return;
    }
    let flags = records[r].flags;
    let triangles = records[r].corners / 3u;
    // (Only what is solid, which the game's lights do not light, whose textures move.)
    if ((flags & 1024u) == 0u || triangles == 0u || (flags & 8u) != 0u || (flags & 2048u) == 0u) {
        return;
    }
    let first = records[r].first_corner;
    // Triangles evenly through the draw, and a place on each (the same from one picture to the
    // next: the plastic number's sequence, as `even_pair`), as weights of its corners 1 and 2 in
    // the scene's order, as a ray's hit has them.
    let t = min((i * triangles + triangles / 2u) / MATERIAL_TRIES, triangles - 1u);
    let by = fract(vec2<f32>(0.5) + f32(i) * vec2<f32>(0.7548776662, 0.5698402909));
    let u = sqrt(by.x);
    let bary = vec2<f32>(u * (1.0 - by.y), u * by.y);
    let c = (first + t * 3u) * 3u;
    let p0 = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
    let p1 = vec3<f32>(corners[c + 3u], corners[c + 4u], corners[c + 5u]);
    let p2 = vec3<f32>(corners[c + 6u], corners[c + 7u], corners[c + 8u]);
    let n = cross(p1 - p0, p2 - p0);
    let area = length(n);
    // (A triangle of no size, or of corners that are no places: nothing of it in the sums.)
    if (!(area > 0.0 && area < 1e30)) {
        return;
    }
    let face = n / area;
    let place = p0 + (p1 - p0) * bary.x + (p2 - p0) * bary.y;
    // The game's glows that lie on it there, on either side: the nearest few that a ray through
    // the place meets.
    let reach = clamp(0.5 * sqrt(area), LAYER_LEAST, LAYER_MOST);
    var none: Hit;
    none.found = false;
    let g = gather(place + face * reach, -face, 0.0, 2.0 * reach, RAY_FLAG_NONE, MASK_GLOWS, none);
    // The surface's own colour, then each glow's over it. (In one place: see the head of this
    // file.)
    var shown = vec3<f32>(0.0);
    var own = vec3<f32>(0.0);
    for (var j = 0u; j <= g.count; j++) {
        var h = Hit(true, 0.0, r, t, bary, true);
        if (j > 0u) {
            h = g.held[j - 1u];
        }
        let layer = candidate_color(h, -face, 0.0);
        if (j == 0u) {
            // (Where its alpha test cuts it out, there is none of it: what is in its texture
            // there is filler.)
            if ((rec.flags & 1u) != 0u && !alpha_passes(layer.a)) {
                return;
            }
            own = clamp(layer.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
            shown = own;
        } else if (alpha_passes(layer.a)) {
            shown += layer.rgb * select(1.0, layer.a, (rec.flags & 32u) != 0u);
            // (It lies on this draw: see `cs_material_end`. On the last of them in the scene,
            // where it lies on several: the same one every picture.)
            atomicMax(&gathered[h.record * 8u + 7u], r + 1u);
        }
    }
    // (A large triangle counts for more: it is more of the surface.)
    shown = clamp(shown, vec3<f32>(0.0), vec3<f32>(1.0));
    let at = r * 8u;
    gather_in(at, area * shown.r);
    gather_in(at + 1u, area * shown.g);
    gather_in(at + 2u, area * shown.b);
    gather_in(at + 3u, area * own.r);
    gather_in(at + 4u, area * own.g);
    gather_in(at + 5u, area * own.b);
    gather_in(at + 6u, area);
}

@compute @workgroup_size(64)
fn cs_material_end(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = id.x;
    if (r >= trace.records) {
        return;
    }
    if ((records[r].flags & 1024u) == 0u) {
        // (A glow, or what is seen through: marked where it lies on a surface that gives light
        // all over. One that does so in part is still lit by its glows.)
        let on = atomicLoad(&gathered[r * 8u + 7u]);
        var mark = 0.0;
        if (on != 0u && glows_on_the_whole(gathered_colors(on - 1u)[0]) >= 0.999) {
            mark = glow_mark();
        }
        emits[r] = Emits(vec4<f32>(mark, 0.0, 0.0, 0.0), vec4<f32>(0.0));
        return;
    }
    // (Nothing gathered of it: no light of its own.)
    let colors = gathered_colors(r);
    let gives = glows_on_the_whole(colors[0]);
    emits[r] = Emits(vec4<f32>(gives, colors[0]), vec4<f32>(colors[0] - colors[1], 0.0));
    // (And listed, for `given_light_to` to pick from.)
    if (gives > 0.0 && records[r].corners >= 3u) {
        let k = atomicAdd(&gathered[givers_at()], 1u);
        atomicStore(&gathered[givers_at() + 1u + k], r);
    }
}

// Where the list of the draws that give light of their own this picture is in `gathered`, past the
// records' own words (see `cs_material_end`): how many, then each one's record.
fn givers_at() -> u32 {
    return trace.records * 8u;
}

// The colour of `h`, which a ray going `dir` from where its cone is `width` wide met: see
// `stages_color`. Leaves `pc`, `rec` and the units with its draw's.
fn candidate_color(h: Hit, dir: vec3<f32>, width: f32) -> vec4<f32> {
    use_record(h.record);
    return stages_color(h.prim, corner_weights(h.bary), dir, width + h.t * trace.pixel_angle);
}

// The stages' result for `h`, only its alpha where no colour is wanted (`with_color` not set):
// an alpha test takes nothing else.
fn candidate_stages(h: Hit, dir: vec3<f32>, width: f32, with_color: bool) -> vec4<f32> {
    use_record(h.record);
    let colors = stages_setup(h.prim, corner_weights(h.bary), dir, width + h.t * trace.pixel_angle);
    return vec4<f32>(stages_lean(colors[0], colors[1], with_color)) / 255.0;
}

// Whether the draw's alpha test passes alpha `a` (0-1).
fn alpha_passes(a: f32) -> bool {
    let ai = i32(round(a * 255.0));
    let at = alpha_test_word();
    let pass0 = alpha_compare((at >> 16u) & 7u, ai, i32(at & 255u));
    let pass1 = alpha_compare((at >> 19u) & 7u, ai, i32((at >> 8u) & 255u));
    switch (at >> 22u) & 3u {
        case 1u: { return pass0 || pass1; }
        case 2u: { return pass0 != pass1; }
        case 3u: { return pass0 == pass1; }
        default: { return pass0 && pass1; }
    }
}

// ---------------------------------------------------------------------------------------------
// Rays.
// ---------------------------------------------------------------------------------------------

struct Hit {
    found: bool,
    t: f32,
    record: u32,
    prim: u32,
    bary: vec2<f32>,
    front: bool,
}

// How much a surface seen through hides what is behind it where its alpha is this or more.
var<private> see_through_alpha: f32 = 0.5;
// Whether a ray meets the surfaces that show a copy of the screen alone (else all but those).
var<private> copies_only: bool = false;
// What the nearest surface seen through reflects (see `see_through_light`), and its distance in
// front of the camera (a; 0 where there is none).
var<private> see_through_shine: vec4<f32>;
// The draws of the surface seen through and of the one that shows a copy of the screen, or NO_RECORD.
var<private> see_through_records: vec2<u32>;
// What shades a light: what is seen through too for what the camera sees, only what is solid
// for the surfaces paths meet (each of their shadow rays met grass cards and particles, which
// doubled the time the light took).
var<private> shadow_mask: u32 = MASK_SCENE;
// How far from the surface seen through its light's shadow rays start looking (0 for all others):
// see `LAYER_CLEARANCE`.
var<private> shadow_start: f32 = 0.0;
// And how far a shadow ray looks (timing aid for now).
var<private> shadow_reach: f32 = 1e30;

// The nearest surface along a ray (or, with `RAY_FLAG_TERMINATE_ON_FIRST_HIT`, any): alpha tested
// ones are tested where the ray meets them, and those seen through hide what is behind them
// where their alpha is `see_through_alpha` or more.
fn shoot(origin: vec3<f32>, dir: vec3<f32>, t_max: f32, flags: u32, mask: u32, width: f32) -> Hit {
    return shoot_between(origin, dir, 0.0, t_max, flags, mask, width);
}

// A ray that leaves a surface lifted off its flat triangle (`Surface::near` above 0) passes the
// backs of the triangles within `near` of it: lifted onto the rounded surface the game's normals
// make, it stands behind the triangles next to its own, and the rays that left it at a slant met
// their backs, as if inside the model (Mario's face on the title screen, in dark specks and
// blocks). Further on, a ray meets whatever it meets. (A one-sided solid seen from outside shows
// a ray its front first; a two-sided surface is met from either side.) It is shot once, and again
// only where it met a back that near: shot in two parts each time, the light took a third longer.
// (Shot again in a loop, from one place: each call of a function that meets surfaces is a copy of
// the game's texture stages in the compiled shader, which came to 3.8 MB with all of them.)
fn shoot_off(origin: vec3<f32>, dir: vec3<f32>, t_max: f32, flags: u32, mask: u32, width: f32, near: f32) -> Hit {
    var t_min = 0.0;
    var to = t_max;
    var ray_flags = flags;
    var part = 0u;
    var h: Hit;
    loop {
        h = shoot_between(origin, dir, t_min, to, ray_flags, mask, width);
        if (part == 0u) {
            if (!(near > 0.0) || !h.found || h.front || h.t >= near) {
                break;
            }
            // The triangles' fronts within `near`.
            to = min(near, t_max);
            ray_flags = flags | RAY_FLAG_CULL_BACK_FACING;
        } else if (part == 1u) {
            if (h.found || near >= t_max) {
                break;
            }
            // And all past it.
            t_min = near;
            to = t_max;
            ray_flags = flags;
        } else {
            break;
        }
        part += 1u;
    }
    return h;
}

// How many of the surfaces a ray meets that are not opaque (cut out, seen through, glows) a
// query holds, nearest first, for their alpha test to be run after it (see `gather`).
const HELD: u32 = 4u;
// How many times a ray is looked along again, past those held, before what is further on is
// taken to let it through. (Rarely more than once: a dense field of grass cards seen from low
// down. Each time costs only where it is reached.)
const GATHERS: u32 = 16u;

// What a ray met (see `gather`): the nearest opaque surface (or, with
// `RAY_FLAG_TERMINATE_ON_FIRST_HIT`, any), and the nearest `count` of the others before it, in
// order (see `before`); whether there were more.
struct Gathered {
    solid: Hit,
    count: u32,
    more: bool,
    held: array<Hit, HELD>,
}

// Whether what a ray met at `t`, of record `r`, triangle `p`, comes before `h`: nearer, or as near
// and of an earlier record or triangle (so that two as near are taken one after the other).
fn before(t: f32, r: u32, p: u32, h: Hit) -> bool {
    return t < h.t || (t == h.t && (r < h.record || (r == h.record && p < h.prim)));
}

// The record whose surfaces do not count (NO_RECORD: none): what a ray leaves, where that is a rope
// or a ribbon the game draws as it goes (bit 7 of its flags). Those come with no normals, and the
// vine of Honeybloom Galaxy inside out, so that what is seen of it is the far wall of its tube,
// from within: the rays that left it met the wall before it, and it was black.
var<private> not_by: u32 = NO_RECORD;

// Mario's own draws (record flag, see `PLAYER` in trace.rs): while he is in the air his shadow
// goes over to the game's own drop shadow (see `shadow_swap` in the game), by how far it has
// gone (`trace.flags` bits 26-31, 0 to 63). His triangles are then not opaque, and are met as
// opaque by every ray, or by none while `player_out` is set: the shadow rays that look past him.
const PLAYER: u32 = 0x80000000u;
var<private> player_out: bool = false;

fn player_fade() -> f32 {
    return f32(trace.flags >> 26u) / 63.0;
}

// The surfaces a ray meets between `t_min` and `t_max`: past `since` (where `since.found`), what
// was met before. The query confirms none of those that are not opaque, and no material code is
// run while it is open: the caller runs their alpha tests after it, nearest first, each caller in
// one place (see the head of this file). (Kept as a call, the texture stages in the middle of a
// query lost the graphics device on an RTX 5090.)
fn gather(origin: vec3<f32>, dir: vec3<f32>, t_min: f32, t_max: f32, flags: u32, mask: u32, since: Hit) -> Gathered {
    var g: Gathered;
    g.count = 0u;
    g.more = false;
    var q: ray_query;
    rayQueryInitialize(&q, scene, RayDesc(flags, mask, t_min, t_max, origin, dir));
    while (rayQueryProceed(&q)) {
        let c = rayQueryGetCandidateIntersection(&q);
        if (c.kind != RAY_QUERY_INTERSECTION_TRIANGLE) {
            continue;
        }
        let r = c.instance_custom_data + c.geometry_index;
        let p = c.primitive_index;
        if (r == not_by) {
            continue;
        }
        // (Mario in the air: passed, or met as an opaque surface is, those of his draws that were
        // opaque before: see `PLAYER`.)
        if ((records[r].flags & PLAYER) != 0u) {
            if (player_out) {
                continue;
            }
            if ((records[r].flags & (1u | 16u)) == 0u) {
                rayQueryConfirmIntersection(&q);
                continue;
            }
        }
        if (since.found && !(before(since.t, since.record, since.prim, Hit(true, c.t, r, p, c.barycentrics, c.front_face)))) {
            continue;
        }
        // Held in order, the nearest: past the last one held when all are taken, it is one more.
        if (g.count == HELD) {
            g.more = true;
            if (!before(c.t, r, p, g.held[HELD - 1u])) {
                continue;
            }
        } else {
            g.count += 1u;
        }
        var i = g.count - 1u;
        while (i > 0u && before(c.t, r, p, g.held[i - 1u])) {
            g.held[i] = g.held[i - 1u];
            i -= 1u;
        }
        g.held[i] = Hit(true, c.t, r, p, c.barycentrics, c.front_face);
    }
    let c = rayQueryGetCommittedIntersection(&q);
    g.solid = Hit(c.kind != RAY_QUERY_INTERSECTION_NONE, c.t, c.instance_custom_data + c.geometry_index, c.primitive_index, c.barycentrics, c.front_face);
    // (What was held past an opaque surface met later does not count; nor do those not held,
    // which were further still.)
    if (g.solid.found) {
        while (g.count > 0u && g.held[g.count - 1u].t > g.solid.t) {
            g.count -= 1u;
            g.more = false;
        }
    }
    return g;
}

fn shoot_between(origin: vec3<f32>, dir: vec3<f32>, t_min: f32, t_max: f32, flags: u32, mask: u32, width: f32) -> Hit {
    var solid: Hit;
    solid.found = false;
    var since: Hit;
    since.found = false;
    var start = t_min;
    var to = t_max;
    for (var n = 0u; n < GATHERS; n++) {
        let g = gather(origin, dir, start, to, flags, mask, since);
        if (g.solid.found) {
            solid = g.solid;
            to = g.solid.t;
        }
        // The nearest that its alpha test keeps (and, if it is seen through, that hides what
        // is behind it) is what the ray meets.
        for (var i = 0u; i < g.count; i++) {
            let h = g.held[i];
            // (A surface that shows a copy of the screen, water or ice, is met only by the
            // pixels' rays that look for one, for what it reflects: every other ray goes through
            // it. See `see_through_light`.)
            if (((records[h.record].flags & 256u) != 0u) != copies_only) {
                since = h;
                continue;
            }
            if (copies_only) {
                return h;
            }
            let color = candidate_stages(h, dir, width, false);
            if (alpha_passes(color.a) && ((rec.flags & 16u) == 0u || color.a >= see_through_alpha)) {
                return h;
            }
            since = h;
        }
        if (!g.more) {
            break;
        }
        start = since.t;
    }
    return solid;
}

// A point picked to light a surface by (`glow_light_to`, `given_light_to`), with what its light is
// but for what is in the way: the shadow ray `shadowed` casts to it is the same for both, and is
// cast from one place in `cs_bounce` (it is a large part of the pass: see `direct_light`).
struct Lighter {
    found: bool,
    from_here: vec3<f32>,
    dir: vec3<f32>,
    reach: f32,
    light: vec3<f32>,
}

fn no_lighter() -> Lighter {
    return Lighter(false, vec3<f32>(0.0), vec3<f32>(0.0), 0.0, vec3<f32>(0.0));
}

// The light of a picked point on surface `s`, with what is in the way of it (through what is seen
// through, as a bounce goes; from `s.near` on).
fn shadowed(l: Lighter, s: Surface) -> vec3<f32> {
    if (!l.found) {
        return vec3<f32>(0.0);
    }
    let through = light_through(l.from_here, l.dir, 0.0, l.reach, MASK_SOLIDS, s.near);
    return at_most(l.light * through, MOST_LIGHT);
}

// How many points on the game's glows each surface the camera sees weighs, to pick the one it
// is lit by (see `glow_light_to`).
const GLOW_TRIES: u32 = 8u;
const PI: f32 = 3.14159265;

// The light of the game's glows (see `GLOWS` in trace.rs) on surface `s`, which the camera sees,
// as a part of its light in the open, for its colour to multiply: what a diffuse surface gets
// from them, each glow taken for a surface that gives the light the console adds to the picture
// where it is drawn (its colour, by its alpha where it is added by it), as far as nothing is in
// the way. One point on one glow a pixel, with a shadow ray to it from `origin`: picked from
// `GLOW_TRIES` (each a glowing draw at random, one of its triangles, a point on it) by the light
// each would give with nothing in the way, and weighed so that the light comes out right on
// average (resampled importance sampling: J. Talbot and others, 2005). Glows further than
// `OPEN_DISTANCE` give none. (Before, the paths' first bounce found glows by chance, as it went
// through them: their light came out in specks, which the denoisers took for noise, and only what
// the bounce met first shaded it.)
fn glow_light_to(s: Surface, origin: vec3<f32>, width: f32) -> Lighter {
    let first = trace.glow_record;
    // (The glows alone: the records after them are other things. Taken for glows, they lit what was
    // near them by their colour.)
    let draws = min(trace.glows, trace.records - min(first, trace.records));
    if (draws == 0u) {
        return no_lighter();
    }
    var total = 0.0;
    var picked = 0u;
    var picked_prim = 0u;
    var picked_bary = vec2<f32>(0.0);
    var picked_to = vec3<f32>(0.0);
    for (var i = 0u; i < GLOW_TRIES; i++) {
        let r = first + min(u32(rand() * f32(draws)), draws - 1u);
        let tris = records[r].corners / 3u;
        let t = min(u32(rand() * f32(tris)), max(tris, 1u) - 1u);
        let u = sqrt(rand());
        let v = rand();
        // (Not one that lies on a surface that gives light of its own: its light is that
        // surface's. See `cs_material`.)
        if (tris == 0u || emits[r].whole.x == glow_mark()) {
            continue;
        }
        // (A point on the triangle, all as likely, as weights of its corners 1 and 2 in the
        // scene's order, as a ray's hit has them.)
        let c = (records[r].first_corner + t * 3u) * 3u;
        let p0 = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
        let p1 = vec3<f32>(corners[c + 3u], corners[c + 4u], corners[c + 5u]);
        let p2 = vec3<f32>(corners[c + 6u], corners[c + 7u], corners[c + 8u]);
        let bary = vec2<f32>(u * (1.0 - v), u * v);
        let to = p0 + (p1 - p0) * bary.x + (p2 - p0) * bary.y - s.position;
        let d2 = dot(to, to);
        let n = cross(p1 - p0, p2 - p0);
        if (!(d2 > 1e-6) || d2 > OPEN_DISTANCE * OPEN_DISTANCE || !(dot(n, n) > 0.0)) {
            continue;
        }
        let dir = to * inverseSqrt(d2);
        let facing = dot(s.normal, dir);
        let cosine = select(max(facing, 0.0), abs(facing), s.thin);
        // The light the point stands for, but for the glow's own (with nothing in the way: the
        // cosines at both ends over the distance squared), over how likely it was picked (one
        // over the draws, the draw's triangles and the triangle's area, half of `n`'s length).
        let w = cosine * abs(dot(n, dir)) * 0.5 / d2 * f32(draws) * f32(tris);
        total += w;
        if (w > 0.0 && rand() * total < w) {
            picked = r;
            picked_prim = t;
            picked_bary = bary;
            picked_to = to;
        }
    }
    if (!(total > 0.0)) {
        return no_lighter();
    }
    let dist = length(picked_to);
    let dir = picked_to / dist;
    let color = candidate_color(Hit(true, dist, picked, picked_prim, picked_bary, true), dir, width);
    if (!alpha_passes(color.a)) {
        return no_lighter();
    }
    let light = to_linear(color.rgb) * select(1.0, color.a, (rec.flags & 32u) != 0u);
    // (Through what is seen through, as a bounce goes; a thin surface from the side the glow is.)
    var from_here = origin;
    if (dot(dir, s.face) <= 0.0) {
        if (!s.thin) {
            return no_lighter();
        }
        from_here = s.position - s.face * ray_offset(s.position);
    }
    return Lighter(true, from_here, dir, dist, light * (total / f32(GLOW_TRIES)) / PI);
}

// How many points on the surfaces that give light of their own each surface the camera sees
// weighs, to pick the one it is lit by (see `given_light_to`).
const GIVEN_TRIES: u32 = 8u;

// The light of the surfaces that give light of their own (lava, embers: see `cs_material`) on
// surface `s`, which the camera sees, as a part of its light in the open, for its colour to
// multiply, as `glow_light_to` has the game's glows: one point on one of them a pixel, with a shadow
// ray to it, picked from `GIVEN_TRIES` (each a draw of the list at random, one of its triangles,
// a point on it) by the light each would give with nothing in the way, by the colour its draw
// gives on the whole, and weighed so that the light comes out right on average. From as far off as
// it is: light falls off as the distance squared, and no more. (Before, a path's first bounce
// found them by chance, within `OPEN_DISTANCE` and less towards its end: the stone by a sea of
// lava was lit by it in specks, and the light came and went with how far off the lava was.)
fn given_light_by(s: Surface, origin: vec3<f32>, tries: u32) -> vec3<f32> {
    return shadowed(given_light_to(s, origin, tries), s);
}

// How many points a surface seen in a reflection weighs (see `light_along`): fewer, as what is
// reflected is seen blurred, and dimmer.
const REFLECTED_GIVEN_TRIES: u32 = 2u;

// Whether a surface seen in a reflection is lit by what gives light of its own (`light_along`):
// in `cs_bounce` alone, whose numbers by chance differ from pixel to pixel and frame to frame and
// are denoised. The layer seen through (`cs_layer`) is not denoised, and its numbers by chance
// would be the same for every pixel, every frame: the light of the same two points of one
// draw on all of what its water and ice reflect.
var<private> reflections_given: bool = false;

fn given_light_to(s: Surface, origin: vec3<f32>, tries: u32) -> Lighter {
    let at = givers_at();
    let draws = min(atomicLoad(&gathered[at]), trace.records);
    if (draws == 0u) {
        return no_lighter();
    }
    var total = 0.0;
    var picked = 0u;
    var picked_to = vec3<f32>(0.0);
    var picked_bright = 0.0;
    for (var i = 0u; i < tries; i++) {
        let r = atomicLoad(&gathered[at + 1u + min(u32(rand() * f32(draws)), draws - 1u)]);
        let tris = records[r].corners / 3u;
        let t = min(u32(rand() * f32(tris)), max(tris, 1u) - 1u);
        let u = sqrt(rand());
        let v = rand();
        let c = (records[r].first_corner + t * 3u) * 3u;
        let p0 = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
        let p1 = vec3<f32>(corners[c + 3u], corners[c + 4u], corners[c + 5u]);
        let p2 = vec3<f32>(corners[c + 6u], corners[c + 7u], corners[c + 8u]);
        let bary = vec2<f32>(u * (1.0 - v), u * v);
        let to = p0 + (p1 - p0) * bary.x + (p2 - p0) * bary.y - s.position;
        let d2 = dot(to, to);
        let n = cross(p1 - p0, p2 - p0);
        let bright = emits[r].whole.x * luminance(to_linear(emits[r].whole.yzw));
        if (!(d2 > 1e-6) || !(dot(n, n) > 0.0) || !(bright > 0.0)) {
            continue;
        }
        let dir = to * inverseSqrt(d2);
        let facing = dot(s.normal, dir);
        let cosine = select(max(facing, 0.0), abs(facing), s.thin);
        // (As `glow_light_to`'s, by how bright the draw is too.)
        let w = bright * cosine * abs(dot(n, dir)) * 0.5 / d2 * f32(draws) * f32(tris);
        total += w;
        if (w > 0.0 && rand() * total < w) {
            picked = r;
            picked_to = to;
            picked_bright = bright;
        }
    }
    if (!(total > 0.0)) {
        return no_lighter();
    }
    let dist = length(picked_to);
    let dir = picked_to / dist;
    // The colour its draw shows on the whole (with the glows that lie on it; the display's signal,
    // as light), not its colour at the point: the light of a sea of lava is that of all of it, and
    // the texture stages run again for the point took as long as the rest of the light from around.
    let light = to_linear(emits[picked].whole.yzw) * (emits[picked].whole.x * EMIT_GAIN);
    var from_here = origin;
    if (dot(dir, s.face) <= 0.0) {
        if (!s.thin) {
            return no_lighter();
        }
        from_here = s.position - s.face * ray_offset(s.position);
    }
    // (Short of the point, whose own surface is solid.)
    return Lighter(true, from_here, dir, max(dist - 2.0 * ray_offset(s.position + picked_to), 0.0), light * (total / f32(tries)) / (picked_bright * PI));
}

// How much of a light gets through to `origin + dir * t_max`: none past what is solid; through
// what is seen through, as much as what is behind it shows through it, as the console blends it:
// what its alpha leaves, and its colour in the rest (a dark grass card casts a shadow, a pale
// bubble of water lets most of the light through: taken for a whole shadow where its alpha was
// half or more, the bubble put a sea level's fish in its shadow). From `t_min` on.
// (From a lifted surface, past the backs of its model's triangles near it: see `shoot_off`, also
// for why it is looked along again in a loop.)
fn light_through(origin: vec3<f32>, dir: vec3<f32>, t_min: f32, t_max: f32, mask: u32, near: f32) -> vec3<f32> {
    var through = vec3<f32>(1.0);
    var to = t_max;
    var start = t_min;
    var ray_flags = RAY_FLAG_NONE;
    var part = 0u;
    loop {
        let t = light_between(origin, dir, start, to, mask, ray_flags);
        if (part == 0u) {
            if (!(near > 0.0) || !blocked || blocked_front || blocked_t >= near) {
                through = t;
                break;
            }
            to = min(near, t_max);
            ray_flags = RAY_FLAG_CULL_BACK_FACING;
        } else if (part == 1u) {
            through = t;
            if (near >= t_max || all(t <= vec3<f32>(0.0))) {
                break;
            }
            start = near;
            to = t_max;
            ray_flags = RAY_FLAG_NONE;
        } else {
            through *= t;
            break;
        }
        part += 1u;
    }
    return through;
}

// How much what is seen through shades, as a part of what its alpha says: light comes through it and
// round it from all sides, the more the further off it is (none is left at `OPEN_DISTANCE`). (In full, the thin water over a dungeon's floor shaded the floor black,
// and a glass dome all that is in it.)
const SHADE_OF_THIN: f32 = 0.35;

// Whether `surface` is to find where the surface was in the picture before: for what the
// camera sees, whose motion the upscalers are given, alone.
var<private> wants_before: bool = false;

// What the last shadow ray met, if anything (any of what is in the way; the nearest where
// `nearest`).
var<private> nearest: bool = false;
var<private> blocked: bool;
var<private> blocked_front: bool;
var<private> blocked_t: f32;
// Whether it was Mario (see `PLAYER`).
var<private> blocked_by_player: bool;
// The shadow rays' own flags, on top: past a path's first surface, what is cut out (alpha tested)
// is passed, its shading not paid for.
var<private> shadow_flags: u32 = RAY_FLAG_NONE;

// The face of the surface a shadow ray leaves (none: 0), and how close over it what lies flat on it
// is passed, where it is drawn from below alone: the undersides of things that are seen through
// from above, as they are culled there, lay dark streaks on the tables of Sweet Mystery Galaxy. (What
// has another side blocks the light with that.)
var<private> leaving: vec3<f32> = vec3<f32>(0.0);
const LID: f32 = 16.0;

fn is_lid(h: Hit) -> bool {
    if (h.t > LID || !h.front) {
        return false;
    }
    let c = (records[h.record].first_corner + h.prim * 3u) * 3u;
    let a = vec3<f32>(corners[c], corners[c + 1u], corners[c + 2u]);
    let n = cross(vec3<f32>(corners[c + 3u], corners[c + 4u], corners[c + 5u]) - a, vec3<f32>(corners[c + 6u], corners[c + 7u], corners[c + 8u]) - a);
    return abs(dot(n, leaving)) > 0.95 * length(n);
}

fn light_between(origin: vec3<f32>, dir: vec3<f32>, t_min: f32, t_max: f32, mask: u32, flags: u32) -> vec3<f32> {
    var through = vec3<f32>(1.0);
    blocked = false;
    blocked_by_player = false;
    // What is seen through shades nothing from `OPEN_DISTANCE` on, and the query that lists the
    // surfaces a ray meets has to go through every one of them (a sea level has a thousand draws of
    // them, which took a third of the card's time for the light of Cosmic Cove's pool): they are
    // listed in a query of their own, as far as they shade.
    let split = (mask & MASK_SEE_THROUGH) != 0u && t_max > OPEN_DISTANCE;
    for (var part = 0u; part < select(1u, 2u, split); part++) {
        let only_seen_through = part == 1u;
        let m = select(select(mask, mask & ~MASK_SEE_THROUGH, split), MASK_SEE_THROUGH, only_seen_through);
        let to = select(t_max, OPEN_DISTANCE, only_seen_through);
        var since: Hit;
        since.found = false;
        var start = t_min;
        for (var n = 0u; n < GATHERS; n++) {
            let g = gather(origin, dir, start, to, select(RAY_FLAG_TERMINATE_ON_FIRST_HIT, RAY_FLAG_NONE, nearest) | flags | shadow_flags, m, since);
            if (g.solid.found && is_lid(g.solid)) {
                since.found = false;
                start = g.solid.t + 0.02;
                continue;
            }
            if (g.solid.found) {
                blocked = true;
                blocked_front = g.solid.front;
                blocked_t = g.solid.t;
                blocked_by_player = (records[g.solid.record].flags & PLAYER) != 0u;
                return vec3<f32>(0.0);
            }
            for (var i = 0u; i < g.count; i++) {
                let h = g.held[i];
                // (What is seen through takes the colour's light: only it has the colour wanted.)
                let color = candidate_stages(h, dir, 1.0, (records[h.record].flags & 16u) != 0u);
                if (alpha_passes(color.a) && (rec.flags & 256u) == 0u) {
                    let thin = (rec.flags & 16u) != 0u;
                    if (thin) {
                        let a = clamp(color.a, 0.0, 1.0) * SHADE_OF_THIN * max(1.0 - h.t / OPEN_DISTANCE, 0.0);
                        through *= (1.0 - a) + a * min(to_linear(color.rgb), vec3<f32>(1.0));
                    }
                    if (!thin || all(through < vec3<f32>(0.01))) {
                        blocked = true;
                        blocked_front = h.front;
                        blocked_t = h.t;
                        blocked_by_player = (records[h.record].flags & PLAYER) != 0u;
                        return vec3<f32>(0.0);
                    }
                }
                since = h;
            }
            if (!g.more) {
                break;
            }
            start = since.t;
        }
    }
    return through;
}

fn fresnel(cosine: f32) -> f32 {
    return reflectance(cosine, 0.04);
}

// How much a smooth surface that reflects `head_on` of the light coming straight at it reflects
// of that coming at `cosine` (Schlick).
fn reflectance(cosine: f32, head_on: f32) -> f32 {
    return head_on + (1.0 - head_on) * pow(1.0 - clamp(cosine, 0.0, 1.0), 5.0);
}

// What the game's water and ice reflect head on (see `see_through_light`): as polished ice in the
// open, where it drew models again turned over under them (`mirrored` in renderer.rs): the game
// makes a mirror of them, which real ice and water (a fiftieth) are not; and what else is seen
// through as glass does (a twenty-fifth), smoke and spray as rough as the pack says.
const ICE_HEAD_ON: f32 = 0.25;
const SEEN_THROUGH_HEAD_ON: f32 = 0.04;
// The roughness from which a surface seen through reflects nothing as a mirror does (see
// `reflection`): what the pack takes for leaves, grass, cloth, rock, smoke.
const SEEN_THROUGH_ROUGH: f32 = 0.8;

// The game puts a light where what gives it is, in it: a Luma's glow, a lamp's flame. What is
// within this distance of a light (in the game's units: Mario is some 150 tall) does not shade
// it, or no ray would ever reach it. (On Sky Station a Luma's yellow light, one of the main
// lights, was cut off by the Luma itself: the light in the open counted it, the light traced
// never did, and the level came out blue.)
const LIGHT_RADIUS: f32 = 80.0;

// A shiny surface's roughness, squared, and how far its reflections spread (radians).
const ROUGHNESS2: f32 = 0.09;
const GLOSS_ANGLE: f32 = 0.25;

// The light the game's lights give surface `s` (by its first colour channel they light, see
// `chan_has_lights`), each one only where it reaches it, in `.diffuse`. (A shiny surface's
// highlights are the console's own, from its specular channel.) `pc` is the surface's draw's.
struct Direct {
    diffuse: vec3<f32>,
    // The diffuse light there would be with nothing in the way.
    open: vec3<f32>,
    // Of a surface the game does not light (see `shares`), what the scene's main light from afar
    // does: whether there is one (`keyed`), its colour, its parts of `diffuse` and of `open`, how
    // much of it comes through what is in its way, and how far the surface is turned to it
    // (0 turned from it, 1 to it: see `TURNED_FROM`).
    keyed: bool,
    key_color: vec3<f32>,
    key: vec3<f32>,
    key_open: vec3<f32>,
    key_through: vec3<f32>,
    key_turn: f32,
}

// A surface the game does not light has its light in its colours, with no shade on the sides
// turned from the light and, where its makers painted none, no shadows: a machine's deck in one
// flat colour came out exactly as the game draws it, whichever way its sides faced, and Mario's
// shadow on it took a fifth of its light at most (the game's main light stands low beside the
// camera, and falls on a floor at a shallow angle, so next to none of the floor's light counted
// as its). So of such a surface's light in the open, the main light's part is at least
// `KEY_LEAST` (as far as `least_around` leaves room: less under a roof), which what is in the
// light's way takes, and so does the surface's own turn from the light, as far as `TURNED_KEEPS`
// leaves: from `TURNED_FROM` (the cosine of the angle of its normal to the light, all of it
// taken) to `TURNED_TO` (none). A floor the light skims stays lit. (The turn takes about half of
// what a shadow does, over a wide angle: a level's own walls have coarse normals, and with all
// of it taken over a narrow one, one triangle of a cave's wall stood out lighter than the next.)
const KEY_LEAST: f32 = 0.35;
const TURNED_FROM: f32 = -0.5;
const TURNED_TO: f32 = 0.2;
const TURNED_KEEPS: f32 = 0.45;

// What picks the point of each light its shadow ray goes to (`cone_dir`).
var<private> light_point: vec2<f32>;

// What `direct_light` and `shares` are told of the surface they light, where what it is made of
// is to show in its light (`wanted`: for what a pixel shows, see `cs_direct`): which way its
// relief faces (`normal`), how much of the relief the lights' part shows (`part`), and its
// highlights' roughness, squared, and what it reflects head on.
struct Relief {
    wanted: bool,
    normal: vec3<f32>,
    part: f32,
    alpha: f32,
    head_on: vec3<f32>,
}

var<private> relief: Relief;

// And what they find by it. The light itself is found by the game's normal, as ever, and
// smoothed over pixels and frames at the soft edges of shadows; what the relief makes of it is
// multiplied in after that (see `out_shade`), from these, which have no noise: the light of
// the lights that cast shadows on the surface, with nothing in the way, by the game's normal
// (`casting`) and by the relief (`casting_relief`), that of the others likewise (`fill`,
// `fill_relief`), and the highlights of those that cast shadows (`highlight`).
//
// `shares` makes of them `shade`: what the lights' part is multiplied by (x: `casting_relief` over
// `casting`), what is added to it (y: `fill_relief` less x times `fill`, as parts of the light in
// the open: together they give each of the two its own relief, however much of the first is
// in shadow), and how the part of the lights that cast shadows that reaches the surface is told
// from the luminance `d` of the lights' part as denoised: `(d - z) * w`, z the others' part and
// w one over theirs (both 0 where theirs is next to none: no highlight to shade, and the
// lights' part would say little of its shadow). And `around`: what the light from around is
// multiplied by (see `shares`).
struct Relieved {
    casting: vec3<f32>,
    casting_relief: vec3<f32>,
    fill: vec3<f32>,
    fill_relief: vec3<f32>,
    highlight: vec3<f32>,
    shade: vec4<f32>,
    around: f32,
}

var<private> relieved: Relieved;

// The least part of a surface's light in the open that the lights that cast shadows give it for
// its highlights to be shown: by less, how much of them reaches it cannot be told from the
// lights' part (a little noise in it would be a lot in them), and the lights graze the surface
// as the game has it.
const LEAST_CASTING: f32 = 0.03;

// Whether `direct_light` takes only the lights that light from afar (no fall-off with distance
// or angle): see `scene_light`.
var<private> far_lights_only: bool = false;

// Whether light `b` (its words in the constants) lights from afar: with no fall-off with distance
// or angle (attenuation function 3 with coefficients other than 1, 0, 0 has).
fn light_from_afar(b: u32, attn_fn: u32) -> bool {
    return !(attn_fn == 3u && any(vec4<f32>(float(b + 5u), float(b + 6u), float(b + 8u), float(b + 9u)) != vec4<f32>(0.0)));
}

// What is left, in a shadow, of the light that casts shadows where it is a glow from below the
// camera (`told_lights` says which draws have one: the light goes with the camera, as the
// game's light data says, and comes from thirty degrees under its level or lower). It is the
// glow of what the player stands on, or of a planet under a ship: light from a wide place,
// not from a point far off, and the ground the player stands on is where it comes from, not
// what hides it. Shaded like a sun, Mario on a warp pad was flat and blue (the pad's yellow
// light is the brightest of his two there, and the ground took all of it). A shadow is three
// tenths as deep on it, coloured ones too.
const GLOW_KEEPS: f32 = 0.7;

fn direct_light(s: Surface, view: vec3<f32>) -> Direct {
    var out: Direct;
    out.diffuse = vec3<f32>(0.0);
    out.open = vec3<f32>(0.0);
    out.keyed = false;
    out.key_color = vec3<f32>(0.0);
    out.key = vec3<f32>(0.0);
    out.key_open = vec3<f32>(0.0);
    out.key_through = vec3<f32>(1.0);
    out.key_turn = 1.0;
    var ctrl = sp_chan(0u);
    if (!chan_has_lights(ctrl)) {
        ctrl = sp_chan(1u);
    }
    if (!chan_has_lights(ctrl)) {
        return out;
    }
    let mask = ((ctrl >> 2u) & 15u) | (((ctrl >> 11u) & 15u) << 4u);
    let diffuse = (ctrl >> 7u) & 3u;
    let attn_fn = (ctrl >> 9u) & 3u;
    let origin = s.lifted + s.face * ray_offset(s.position);
    // Of the lights from afar, only the brightest casts shadows: the others are the game's fill
    // lights (one from below, another from the side), which stand for light from around. (Shadowed
    // by the ground they stand on, walls came out darker than the game draws them.) Lights
    // nearby all do.
    // (Which that is, and which light from afar, is told with the draw, worked out once for
    // every ray that meets it: found here each time, from every light's words, it took a tenth
    // of the pass.)
    let told = rec.flags >> 12u;
    var key = told & 15u;
    // (Mario's shadow on what is not Mario, as far as it has gone over to the game's: see `PLAYER`.
    // By the surface's own record: `rec` may be the scene's light record here.)
    let past_player = player_fade();
    let looks_past = past_player > 0.0 && !s.player;
    // (And whether that light is a glow from below the camera: see `GLOW_KEEPS`.)
    var glow = (told & 4096u) != 0u;
    // What the game does not light is shaded by the brightest light from afar that is no such
    // glow, where there is one (told in the four bits above: see `told_lights`): its light is in
    // its colours, the glow's is not, and a glow from under a floor casts no shadow on it.
    let over = (told >> 13u) & 15u;
    if (far_lights_only && glow && over < 8u) {
        key = over;
        glow = false;
    }
    // Casting a shadow ray shades what it meets (the alpha test): the draw's blocks are put back.
    let own = pc;
    for (var i = 0u; i < 8u; i++) {
        pc = own;
        if ((mask & (1u << i)) == 0u) {
            continue;
        }
        let b = pc.lights + i * 16u;
        let afar = ((told >> (4u + i)) & 1u) != 0u;
        if (far_lights_only && !afar) {
            continue;
        }
        let to_light = vec3<f32>(float(b + 10u), float(b + 11u), float(b + 12u)) - s.position;
        // (A thin surface is lit on the side the light is: see below.)
        let behind = s.thin && dot(to_light, s.face) < 0.0;
        let f = light_factor(i, diffuse, attn_fn, s.position, select(s.normal, -s.normal, behind));
        // (The scene's main light on a surface the game does not light: see `KEY_LEAST`. Not a
        // glow from below the camera, which the ground gives, not a light it is turned from.)
        let scene_key = far_lights_only && afar && i == key && !glow;
        if (scene_key) {
            let away = length(to_light);
            if (away > 0.0 && away <= 1e30) {
                let held = normalize(turned_by(trace.sun_turn, to_light / away));
                out.keyed = true;
                out.key_color = to_linear(rgba(word(b + 3u)).rgb) * trace.light_gain;
                out.key_turn = smoothstep(TURNED_FROM, TURNED_TO, dot(select(s.normal, -s.normal, behind), held));
            }
        }
        if (!(f > 0.0)) {
            continue;
        }
        let dist = length(to_light);
        if (!(dist > 0.0) || dist > 1e30) {
            continue;
        }
        let color = to_linear(rgba(word(b + 3u)).rgb) * trace.light_gain;
        out.open += color * f;
        if (scene_key) {
            // (None comes through, until the ray below says how much does.)
            out.key_open = color * f;
            out.key_through = vec3<f32>(0.0);
        }
        // (The shadows of the light from afar that casts them come from where it is held still:
        // see `Trace::sun_turn`. How much light it gives is the game's.)
        let toward = select(to_light / dist, normalize(turned_by(trace.sun_turn, to_light / dist)), afar && i == key);
        let dir = cone_dir(toward, 0.02, fract(light_point + f32(i) * vec2<f32>(0.3819660113, 0.7236067977)));
        // (What is near the light does not shade it: see `LIGHT_RADIUS`. A thin surface, seen
        // through, lets the light behind it through, and is not shaded by others: a column of
        // smoke shaded itself grey, where the game draws it white.)
        let reach = dist - LIGHT_RADIUS;
        // A light behind the triangle that the game's normal faces (where a rounded model turns
        // from the light) is lit as the game's normal says, but for what else is in the way past
        // the model's own triangles near it, which the ray goes into. (Taken for in shadow, or
        // shaded by the model itself, every triangle turned from the light came out in a dark
        // block where the game draws it lit: on Mario's face, on the title screen.)
        var from_here = origin;
        var start = 0.0;
        if (dot(dir, s.face) <= 0.0) {
            if (s.thin) {
                from_here = s.position - s.face * ray_offset(s.position);
            } else if (dot(dir, s.normal) > 0.0) {
                start = max(s.near, 2.0 * s.size);
            } else {
                continue;
            }
        }
        start = max(start, shadow_start);
        var through = vec3<f32>(1.0);
        var end = min(reach, shadow_reach);
        // The game's lights from afar go with the camera: they stand above and behind it, where
        // they are set in eye space (100000 units up, and as far behind), so that what is seen is
        // lit from where it is seen. What is behind the camera, never in the picture, does not
        // shade them. (On the world maps, the clouds all round the camera cast their shadows on
        // all that was seen: the map came out grey where the game draws it white.)
        if (afar && ((trace.flags >> 8u) & 16384u) == 0u && dir.z > 0.0 && from_here.z < 0.0) {
            end = min(end, -from_here.z / dir.z);
        }
        let mask = select(shadow_mask, MASK_SOLIDS, s.thin);
        if (i == key) {
            main_light = dir;
        }
        if ((!afar || i == key) && end > start) {
            nearest = i == key;
            // (Once more where Mario's shadow is what shaded it and is to go over to the game's:
            // one call in a loop, not two, as the driver puts all of a function's code at each
            // place it is called, and this one's is a large part of the pass.)
            for (var again = 0u; again < 2u; again++) {
                through = light_through(from_here, dir, start, end, mask, select(s.near, 0.0, start > 0.0));
                if (again == 0u && looks_past && blocked && blocked_by_player && all(through <= vec3<f32>(0.0))) {
                    player_out = true;
                } else {
                    break;
                }
            }
            if (player_out) {
                through *= past_player;
                player_out = false;
            }
            if (nearest && blocked && all(through <= vec3<f32>(0.0))) {
                let round = ROUND_FAR * smoothstep(ROUND_FROM, ROUND_TO, blocked_t);
                through = vec3<f32>(max(openness.roofed * smoothstep(0.35 * ROOF, ROOF, blocked_t), round));
            }
            nearest = false;
            if (glow && i == key) {
                through = mix(through, vec3<f32>(1.0), GLOW_KEEPS);
            }
        }
        pc = own;
        out.diffuse += color * f * through;
        if (scene_key) {
            out.key = color * f * through;
            out.key_through = through;
        }
        if (relief.wanted) {
            // By the relief: as much more or less than by the game's normal as light falling on
            // the one and on the other is (as on a matt surface, whatever the game's own way of
            // lighting; a tenth of the light is added to both, so that where the game's normal
            // turns from the light the relief shows less and less, not without end).
            let l = to_light / dist;
            let mapped = select(relief.normal, -relief.normal, behind);
            let facing = select(s.normal, -s.normal, behind);
            let ratio = mix(1.0, clamp((max(dot(mapped, l), 0.0) + 0.1) / (max(dot(facing, l), 0.0) + 0.1), 0.0, 2.5), relief.part);
            if ((!afar || i == key) && end > start) {
                relieved.casting += color * f;
                relieved.casting_relief += color * f * ratio;
                // (Its highlight: by the light's colour as it is there, without how it falls on
                // the game's normal. Not of a light the game makes highlights by, which has no
                // place.)
                if (attn_fn != 1u) {
                    relieved.highlight += color * light_factor(i, 0u, attn_fn, s.position, l) * highlight_of(mapped, view, l, relief.alpha, relief.head_on);
                }
            } else {
                relieved.fill += color * f;
                relieved.fill_relief += color * f * ratio;
            }
        }
    }
    pc = own;
    return out;
}

// Under a roof (a cave, a room with nothing open to the sky: `Openness::roofed`) what shades from
// the main light shades the less the further off it is, and not at all from here on. (The game
// lights its closed places as if they had no roof, from above: shaded by it, the floor of a cave
// was as dark as the shade all over, with no shadow of anything in it to be seen.)
const ROOF: f32 = 1400.0;
// And out of doors, what is far off shades somewhat less than what is near: up to this much of the
// light comes round it, from the one distance to the other. (A wall all of which lay in the shadow
// of something out of sight was as dark as the shade under a ledge.)
const ROUND_FAR: f32 = 0.5;
const ROUND_FROM: f32 = 1000.0;
const ROUND_TO: f32 = 4000.0;

// Towards the main light from the last surface lit, if it is turned to it (else 0).
var<private> main_light: vec3<f32>;

// The light of the scene's main lights (`trace.light_record`'s) on surface `s` of record `r`,
// which the game does not light, and their ambient light (in `.open`'s place, see `cs_bounce`).
// Only those that light from afar: a light that falls off is an object's own (a Luma's glow,
// Mario's lamp in a dark level), which the game's levels were never lit by; it would cast its
// object's shadow on them, as Mario's of a Luma's yellow light, a blue streak on Sky Station.
// (In `shares`: the light of the game's lights is found in one place, see `shoot_off`.)

// The most a surface is lit, as a part of its light in the open.
const MOST_RATIO: f32 = 1.2;

// The least of a surface's light in the open that comes from around (see `shares`): in the open,
// and where the game's lights reach next to nothing of what is seen, in a cave or a room, whose
// roof is in their way. (The game lights its caves as if they had none: all that was not a wall
// turned to the camera came out in shadow.)
const LEAST_AROUND: f32 = 0.4;
const LEAST_AROUND_INSIDE: f32 = 0.75;

fn least_around() -> vec3<f32> {
    return vec3<f32>(mix(LEAST_AROUND_INSIDE, LEAST_AROUND, smoothstep(0.2, 0.75, openness.open)));
}

// How a surface is lit, as parts of its light in the open (the game's lights with nothing in the
// way, and its ambient light): `.direct`, the part of the lights that reaches it; `.around`, the
// ambient light's part, which stands for the light from around (see `cs_bounce`). `.open` is that
// light in the open, `.ambient` the ambient light. A surface the game does not light is lit by
// the scene's main lights (see `scene_light`); one that is lit by nothing, not even an ambient
// light, has all of its look from around.
struct Shares {
    direct: vec3<f32>,
    around: vec3<f32>,
    open: vec3<f32>,
    ambient: vec3<f32>,
    // How far a surface the game does not light is turned to the scene's main light (1 for any
    // other: see `KEY_LEAST`).
    turned: f32,
}

fn shares(s: Surface, view: vec3<f32>, r: u32) -> Shares {
    // (Whether the textures of the surface's draw move over it: see `emits`.)
    let flowing = (rec.flags & 2048u) != 0u;
    var direct: Direct;
    direct.diffuse = vec3<f32>(0.0);
    direct.open = vec3<f32>(0.0);
    direct.keyed = false;
    var out: Shares;
    out.turned = 1.0;
    out.ambient = s.ambient;
    // (What the game does not light is lit by the scene's main lights, as said above.)
    let scene = !s.lit;
    if (scene) {
        out.ambient = vec3<f32>(0.0);
    }
    if (!scene || trace.light_record != NO_RECORD) {
        if (scene) {
            use_record(trace.light_record);
            // (The ambient light of the channel its lights light: see `direct_light`.)
            out.ambient = to_linear(rgba(xr(select(0x0Bu, 0x0Au, chan_has_lights(sp_chan(0u))))).rgb);
        }
        far_lights_only = scene;
        direct = direct_light(s, view);
        far_lights_only = false;
        if (scene) {
            use_record(r);
        }
    }
    out.open = direct.open + out.ambient;
    relieved.shade = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    relieved.around = 1.0;
    // What flows is not shaded as a level's wall is by its turn from the scene's main light
    // (`KEY_LEAST`): a waterfall's sheet, turned from the sun, came out as an opaque grey-green slab
    // at its foot, where the game draws it as pale water. The light's least part wears off there as the
    // light comes to skim the surface (whole from 12 degrees above it, none from along it): a conveyor
    // belt's or quicksand's shadows are as deep as those on the floor beside it, but under a light that
    // low, where they are fainter.
    let flow_least = select(1.0, smoothstep(0.8, 1.0, direct.key_turn), flowing);
    let turned = select(direct.key_turn, 1.0, flowing);
    if (max(out.open.r, max(out.open.g, out.open.b)) < 1e-3) {
        out.direct = vec3<f32>(0.0);
        out.around = vec3<f32>(1.0);
        if (scene && direct.keyed) {
            // (Lit by nothing as the game has it, and turned from the main light: shaded by that
            // turn alone, see `KEY_LEAST`.)
            let part = min(KEY_LEAST, 1.0 - luminance(least_around())) * flow_least;
            out.turned = turned;
            out.around = vec3<f32>(1.0 - part);
            out.direct = vec3<f32>(part * mix(TURNED_KEEPS, 1.0, turned));
        }
        return out;
    }
    let o = max(out.open, vec3<f32>(1e-3));
    let around = out.ambient / o;
    // (The light from around is at least `LEAST_AROUND` of it all, and half of what it is
    // coloured by: the game's ambient light is often next to none, or of one colour, as its lights
    // fill a scene from every side with no shadow, and the shade came out black, or blue on wood.)
    out.around = max(mix(vec3<f32>(luminance(around)), around, 0.5), least_around());
    let scale = min((1.0 - out.around) / max(1.0 - around, vec3<f32>(1e-3)), vec3<f32>(2.0)) / o;
    out.direct = direct.diffuse * scale;
    // The parts as they were found, for the light from around's relief below.
    let around_found = out.around;
    // What the game does not light: its main light's part, at least `KEY_LEAST` (see there).
    var key_part = 0.0;
    var rest = 1.0;
    let keyed = scene && direct.keyed;
    if (keyed) {
        let now = direct.key_open * scale;
        // (Of the light's own colour, half way to white: as the light from around is.)
        let hue = direct.key_color / max(luminance(direct.key_color), 1e-3);
        let least = flow_least * min(KEY_LEAST, 1.0 - luminance(least_around())) * min(mix(vec3<f32>(1.0), hue, 0.5), vec3<f32>(1.5));
        let part = clamp(max(now, least), vec3<f32>(0.0), vec3<f32>(0.9));
        // (The other lights' parts and the light from around make room for it.)
        let room = (1.0 - part) / max(1.0 - now, vec3<f32>(1e-3));
        let turn = mix(TURNED_KEEPS, 1.0, turned);
        out.turned = turned;
        out.around = out.around * room;
        out.direct = max(out.direct - direct.key * scale, vec3<f32>(0.0)) * room + part * direct.key_through * turn;
        key_part = luminance(part) * turn;
        rest = luminance(room);
    }
    if (relief.wanted) {
        // What the surface's relief makes of its light (see `Relieved`), as parts of its light
        // in the open, as `out.direct` is.
        var casting = luminance(relieved.casting * scale);
        var fill = luminance(relieved.fill * scale);
        var casting_relief = luminance(relieved.casting_relief * scale);
        var fill_relief = luminance(relieved.fill_relief * scale);
        if (keyed) {
            // (As the parts are now: the main light's is the only one that casts shadows on such
            // a surface, and its relief is as it was found, none where the game's light does not
            // reach the surface.)
            let by = select(1.0, casting_relief / casting, casting > 1e-4);
            casting = key_part;
            casting_relief = key_part * by;
            fill *= rest;
            fill_relief *= rest;
        }
        let by_cast = select(1.0, casting_relief / casting, casting > 1e-4);
        let by_all = select(1.0, (casting_relief + fill_relief) / (casting + fill), casting + fill > 1e-4);
        relieved.shade = vec4<f32>(by_cast, fill_relief - by_cast * fill, select(0.0, fill, casting > LEAST_CASTING), select(0.0, 1.0 / casting, casting > LEAST_CASTING));
        // The light from around shows the relief too, by as much of it as is the lights' own:
        // what was taken from their part for it above (`LEAST_AROUND`: light the game's lights
        // give from where they stand, found here as coming from around, since what is in their
        // way does not hide it all). Its relief is theirs. (Without it, a wall in a room, three
        // quarters of whose light is from around, showed a quarter of its relief.)
        let moved = clamp(luminance(around_found - around) / max(luminance(around_found), 1e-3), 0.0, 1.0);
        relieved.around = 1.0 + moved * (by_all - 1.0);
    }
    return out;
}

// How a path's light from around, and how far from the open light its first surface is lit, set
// the chance it goes on past that surface (see `cs_bounce`): one that carries half of it, from a
// surface lit a quarter less (or more) than in the open, always does; one has a quarter of that
// chance at least.
const ROULETTE: f32 = 8.0;
const ROULETTE_LEAST: f32 = 0.25;

// Of a surface the game does not light, the colour past which it glows (see `cs_bounce`), if its
// light in the open is less: three quarters of white.
const GLOW_FROM: f32 = 0.75;

// What a surface a bounce meets passes on of its colour: its hue, a share of it, not how light it
// is (that the game's ambient light says).
const BLEED: f32 = 0.35;

fn tint(c: vec3<f32>) -> vec3<f32> {
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    if (l < 1e-4) {
        return vec3<f32>(1.0);
    }
    return min(mix(vec3<f32>(1.0), c / l, BLEED), vec3<f32>(2.0));
}

// The sky's picture in direction `dir` (what a reflection shows of it).
fn sky(dir: vec3<f32>) -> vec3<f32> {
    return textureSampleLevel(sky_map, sky_sampler, octahedron(dir), 0.0).rgb;
}

// The light coming back along a ray that hit `h` (shading it with its own draw's lights and
// colour), or the light of the sky and `ambient` where it hit nothing. A lit surface hit is
// taken to get a share of `ambient` from further on.
//
// What gives light of its own (see `cs_material`) gives it here as where a path meets it, with
// what the game's glows on it add, and what it hit is lit by those that do (`given_light_to`, by
// fewer points) as what the camera sees is: lava seen in ice is as bright as lava, and the rock
// over it, seen in the ice, as orange as where it is seen straight on. (Before, a reflection
// showed lava as its colour alone, and what stood by it as if there were none.)
fn light_along(h: Hit, dir: vec3<f32>, width: f32, ambient: vec3<f32>) -> vec3<f32> {
    if (!h.found) {
        return sky(dir) + ambient * END_AMBIENT;
    }
    let s = surface(h.record, h.prim, h.bary, dir, width, true);
    let c = to_linear(s.color.rgb);
    let gives = emits[h.record].whole.x;
    var own = vec3<f32>(0.0);
    if (!s.lit && gives > 0.0 && gives <= 1.0) {
        own = (c + to_linear(emits[h.record].glows.xyz)) * (gives * EMIT_GAIN);
    }
    if ((records[h.record].material[1] & 0x20000000u) != 0u) {
        use_record(h.record);
        own = max(own, c * (texel_light(h.prim, h.bary) * EMIT_GAIN));
    }
    // (Not on what gives all of its light itself. After the lights: the shadow rays shade what
    // they meet, which changes `rec`.)
    let given_too = reflections_given && ((trace.flags >> 8u) & 2u) == 0u && gives < 0.999;
    let origin = s.lifted + s.face * ray_offset(s.position);
    // (One call of each, not one in each branch: see `direct_light`.)
    var lights = vec3<f32>(0.0);
    if (s.lit) {
        lights = direct_light(s, -dir).diffuse;
    }
    var given = vec3<f32>(0.0);
    if (given_too) {
        given = given_light_by(s, origin, REFLECTED_GIVEN_TRIES);
    }
    if (!s.lit) {
        return max(c, own) + c * given;
    }
    return c * (lights + ambient * END_AMBIENT + given) + own;
}

// The light of the nearest surface seen through along the pixel's ray `dir` (from the camera)
// before `t_max`, faint ones too, as a part of its light in the open, and its distance in front
// of the camera (w; 0 where there is none): the raster pass lights each surface seen through
// there by it, if it is as far (see `traced_light` in uber.wgsl). As `cs_trace` gives a solid
// surface's, but with the light from around as in the open (no rays look for what hides it, as
// a surface seen through is in the open more than not): no noise, so not denoised.
// The sea, a shore's shallows, and the foam the game lays on them are sheets a few units apart,
// and the sea floor just under. A shadow ray from the sheet seen through that began at the usual
// hair's breadth met them, or the sheet itself, by where the waves put each: a pale patch with a
// ragged edge, lit where the ray got out and shaded where it did not, whose shape changed with
// the camera from one picture to the next. Its rays start this many offsets out instead (about
// 40 units at 3000 from the camera, 5 at 300): past what lies against it, short of anything that
// casts a shadow of its own.
const LAYER_CLEARANCE: f32 = 32.0;

// What the pixel's ray `dir` meets of the layer seen through before `t_max`: the nearest surface
// that its alpha test keeps and that is seen through at 0.125 or more (`seen`), and the nearest
// before it that shows a copy of the screen (`copy`: water, ice, drawn as it is, for what it
// reflects alone). Found by the nearest surface the ray meets, again and again from just past
// it, as the surfaces' alpha is tested only as far as the first that counts: a sea level has
// dozens of sheets, foam and spray along one pixel's ray, and the query that lists every one of
// them (`gather`, as the shadow rays have it) took most of the card's time in the water, in a
// second pass for the copy. (That query is run only over the hair's breadth round each surface
// met, for the sheets that lie in one place with it: see `find_layer`.)
struct Layer {
    seen: Hit,
    copy: Hit,
}

const LAYER_STEPS: u32 = 12u;

// The nearest surface seen through from the camera, between `start` and `t_max`. (A function of
// its own, as `gather` is: the texture stages are not run while a query is open.)
fn nearest_see_through(dir: vec3<f32>, start: f32, t_max: f32) -> Hit {
    var q: ray_query;
    rayQueryInitialize(&q, scene, RayDesc(RAY_FLAG_FORCE_OPAQUE, MASK_SEE_THROUGH, start, t_max, vec3<f32>(0.0), dir));
    rayQueryProceed(&q);
    let c = rayQueryGetCommittedIntersection(&q);
    return Hit(c.kind != RAY_QUERY_INTERSECTION_NONE, c.t, c.instance_custom_data + c.geometry_index, c.primitive_index, c.barycentrics, c.front_face);
}

// How many times the sheets that lie in one place are listed, `HELD` at a time (see `find_layer`).
const LAYER_SAME_PLACE: u32 = 4u;

// What is drawn over the view, not in the world (bit 64 of its flags, `OVER_THE_VIEW`: placed
// with no turn of its own against the eye, see `over_the_view` in renderer.rs), reflects nothing:
// what it shows is drawn on it, it has no surface to be a mirror. The heat that shimmers over lava
// in Shiverburn Galaxy is a sheet with two triangles that shows a copy of the screen, stood up
// across the view, and it was reflected as water is: it showed star bits, Mario and the big switch
// again, faintly, some way up the picture from where they were (the light coming back off it
// towards the camera met them first), and they slid over the ground as the camera moved, the
// "halo" round things there. (Told by its placing, not by how square to the camera it lies:
// water, ice and glass looked at straight on lie as square, and keep their reflections.)
const OVER_THE_VIEW: u32 = 64u;

fn find_layer(dir: vec3<f32>, t_max: f32) -> Layer {
    var out: Layer;
    out.seen.found = false;
    out.copy.found = false;
    var start = 0.0;
    for (var n = 0u; n < LAYER_STEPS; n++) {
        let h = nearest_see_through(dir, start, t_max);
        if (!h.found) {
            break;
        }
        // Every sheet as near as it, within what a float can tell apart, is looked at, in the
        // order `before` has them: the game draws a pool's water as several sheets in one place
        // (what shows a copy of the screen, the surface itself, its ripples), and the nearest of
        // them to the query is any one of them. Stepped past with the one that was met, where
        // that one was the copy or failed its alpha test, the others were never looked at: the
        // pixel got a sheet further back, or none, and was lit as in the open, in specks all
        // over the water (some 1,300 pixels of Cosmic Cove's pool at 1920x1080, where shooting
        // the ray as before this walk had 24).
        let slab = h.t * 2e-5 + 1e-3;
        var since: Hit;
        since.found = false;
        for (var k = 0u; k < LAYER_SAME_PLACE; k++) {
            let g = gather(vec3<f32>(0.0), dir, max(h.t - slab, start), min(h.t + slab, t_max), RAY_FLAG_NONE, MASK_SEE_THROUGH, since);
            for (var i = 0u; i < g.count; i++) {
                let s = g.held[i];
                since = s;
                if ((records[s.record].flags & 256u) != 0u) {
                    // (Not one drawn over the view: see `OVER_THE_VIEW`. Taken as the copy, the
                    // water behind it was not.)
                    if (!out.copy.found && (records[s.record].flags & OVER_THE_VIEW) == 0u) {
                        out.copy = s;
                    }
                    continue;
                }
                let color = candidate_stages(s, dir, 0.0, false);
                if (alpha_passes(color.a) && ((rec.flags & 16u) == 0u || color.a >= 0.125)) {
                    out.seen = s;
                    return out;
                }
            }
            if (!g.more) {
                break;
            }
        }
        // (Past them all.)
        start = h.t + slab;
    }
    return out;
}

fn see_through_light(dir: vec3<f32>, t_max: f32) -> vec4<f32> {
    see_through_shine = vec4<f32>(0.0);
    let layer = find_layer(dir, t_max);
    let h = layer.seen;
    let c = layer.copy;
    see_through_records = vec2<u32>(select(NO_RECORD, h.record, h.found), select(NO_RECORD, c.record, c.found));
    if (c.found) {
        reflection(c, dir, ICE_HEAD_ON);
    } else if (h.found) {
        reflection(h, dir, SEEN_THROUGH_HEAD_ON);
    }
    if (!h.found) {
        return vec4<f32>(0.0);
    }
    let s = surface(h.record, h.prim, h.bary, dir, h.t * trace.pixel_angle, false);
    // (By the middle of each light, as `reflection` is: this layer is not denoised, and a point of
    // the light that moved from pixel to pixel and from frame to frame (`even_pair`) speckled the
    // foam and spray in the shadow's edge, a different speck each picture.)
    let point = light_point;
    light_point = vec2<f32>(0.5);
    shadow_start = ray_offset(s.position) * LAYER_CLEARANCE;
    let here = shares(s, -dir, h.record);
    shadow_start = 0.0;
    light_point = point;
    // (Half of what a solid there would be: smoke is lit through and through.)
    return vec4<f32>(mix(vec3<f32>(1.0), min(here.direct + here.around, vec3<f32>(MOST_RATIO)), 0.5), min(-s.position.z, TRACED_FARTHEST));
}

// What the surface seen through that the pixel's ray `dir` met at `h` reflects (into
// `see_through_shine`), as much as a smooth surface does from where it is seen, as one that
// reflects `head_on` of the light coming straight at it: water, ice, glass, with the models over
// them (the game's own reflections there are of a picture, or of the models drawn again turned
// over, which are left out: see `mirrored` in renderer.rs). In the one direction, lit by the
// middle of each light: no noise, as the rest of it. Of what is around it, not the sky: the game
// gave water its colour by the sky already, and the sky added again washed it out, milky. Not on
// what the game's lights light, a character's dress drawn seen through: water and ice show a
// copy of the screen, or are not lit.
fn reflection(h: Hit, dir: vec3<f32>, head_on: f32) {
    let s = surface(h.record, h.prim, h.bary, dir, h.t * trace.pixel_angle, false);
    let r = reflect(dir, s.normal);
    // (What the pack says is rough reflects nothing this way: blades of grass, leaves, smoke.
    // What shows a copy of the screen is water or ice, whatever it is taken for.)
    var smooth_part = 1.0;
    if ((rec.flags & 256u) == 0u && (rec.material[1] & 0x1000000u) != 0u) {
        smooth_part = 1.0 - smoothstep(SEEN_THROUGH_ROUGH - 0.1, SEEN_THROUGH_ROUGH, f32(rec.material[2] & 255u) / 255.0);
    }
    // (Nor what is drawn over the view: see `OVER_THE_VIEW`.)
    if ((rec.flags & OVER_THE_VIEW) != 0u) {
        return;
    }
    if (dot(r, s.face) <= 0.0 || ((rec.flags & 256u) == 0u && (rec.flags & 8u) != 0u) || smooth_part <= 0.0) {
        return;
    }
    let width = h.t * trace.pixel_angle;
    let point = light_point;
    light_point = vec2<f32>(0.5);
    let back = shoot_off(s.lifted + s.face * ray_offset(s.position), r, 1e30, RAY_FLAG_NONE, MASK_SOLIDS, width, s.near);
    if (back.found) {
        // (Seen from the side its normal turns from, the light is reflected as if head on: a
        // cosine of 0 would make it a mirror.)
        let light = at_most(light_along(back, r, width + back.t * trace.pixel_angle, s.ambient), MOST_LIGHT);
        see_through_shine = vec4<f32>(reflectance(abs(dot(s.normal, -dir)), head_on) * smooth_part * light, min(-s.position.z, TRACED_FARTHEST));
    }
    light_point = point;
}

// ---------------------------------------------------------------------------------------------
// The sky.
// ---------------------------------------------------------------------------------------------

@compute @workgroup_size(8, 8)
fn cs_sky(@builtin(global_invocation_id) id: vec3<u32>) {
    // (Once a picture, before its light is traced: how open it is seen to be, from the picture
    // before, a little at a time, as eyes get used to a room; at once for the first of a scene.)
    if (id.x == 0u && id.y == 0u) {
        let seen = atomicExchange(&openness.seen, 0u);
        let lit = atomicExchange(&openness.lit, 0u);
        let sky = atomicExchange(&openness.sky, 0u);
        let rays = atomicExchange(&openness.rays, 0u);
        if ((trace.flags & 0x1000000u) != 0u) {
            openness.known = 0u;
        }
        if (rays > 32u) {
            let now = 1.0 - smoothstep(0.02, 0.15, f32(sky) / f32(rays));
            openness.roofed = mix(openness.roofed, now, select(1.0, 0.04, openness.known > 2u));
        } else if (openness.known == 0u) {
            openness.roofed = 0.0;
        }
        if (seen > 64u) {
            let now = f32(lit) / 255.0 / f32(seen);
            openness.open = mix(openness.open, now, select(1.0, 0.04, openness.known > 2u));
            openness.known = min(openness.known + 1u, 8u);
        } else if (openness.known == 0u) {
            openness.open = 1.0;
        }
    }
    let size = textureDimensions(sky_out);
    if (id.x >= size.x || id.y >= size.y) {
        return;
    }
    let dir = from_octahedron((vec2<f32>(id.xy) + 0.5) / vec2<f32>(size));
    let h = shoot(vec3<f32>(0.0), dir, 1e30, RAY_FLAG_NONE, MASK_SKY, 0.0);
    var color = vec3<f32>(0.0);
    if (h.found) {
        let s = surface(h.record, h.prim, h.bary, dir, h.t * 0.05, true);
        color = to_linear(s.color.rgb);
    }
    textureStore(sky_out, id.xy, vec4<f32>(color, 1.0));
}

// ---------------------------------------------------------------------------------------------
// Each pixel's light.
// ---------------------------------------------------------------------------------------------

// The way through the centre of pixel `p`, as the raster pass sees it: through the viewport and the
// projection back from Vulkan's framebuffer (y down) to the game's eye space, less this picture's
// shift.
fn camera_ray(p: vec2<u32>) -> vec3<f32> {
    let ndc = (vec2<f32>(p) + 0.5 - vec2<f32>(trace.view_x, trace.view_y)) / vec2<f32>(trace.view_w, trace.view_h) * 2.0 - 1.0
        - vec2<f32>(trace.jitter_x, trace.jitter_y);
    return normalize(vec3<f32>((ndc.x + trace.p1) / trace.p0, (-ndc.y + trace.p3) / trace.p2, -1.0));
}

// What each pixel shows, and how much of the game's lights reaches it, as a part of its light in
// the open (see `Shares`). The picture is the surface's colour as the console lights it times that
// part and the light from around's (`cs_bounce`; see `traced_light` in uber.wgsl): in the open its
// look is the game's, and shadows, what stands close and the surfaces around change it. (Lit as
// the light traced, the game's objects came out darker or brighter than the game draws them: its
// lights and ambient colours are made for the console's way of lighting.)
//
// This is done for every pixel of every picture, and apart from the light from around: all but
// the soft edges of shadows is free of noise, so the denoiser need not gather it over the frames
// before, and a shadow is where the thing that casts it is, now. (Gathered with the light from
// around, over 32 frames, shadows came in late and trailed behind what moved.)
// Whether this pipeline is made for the upscalers that do without what DLSS Ray Reconstruction
// is given: the colour of what each pixel shows and more (see `out_albedo`). A specialisation
// constant (see `PLAIN_CONSTANT` in trace.rs), set where the card has no Ray Reconstruction, so that
// the pipeline has none of the game's texture stage code that takes, which with the rays' own it had
// no room for. (Not set, the pipeline does it all.)
var<private> pt_plain: u32 = 0x5BEC0100u;

@compute @workgroup_size(8, 8)
fn cs_direct(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= trace.width || id.y >= trace.height) {
        return;
    }
    let dir = camera_ray(id.xy);
    let debug = trace.flags & 15u;
    // (What to leave out, to time it: the layer seen through, the glows, what is seen through
    // in shadow rays. See `trace::Options::debug`.)
    let skip = trace.flags >> 8u;
    shadow_mask = select(MASK_SCENE, MASK_SOLIDS, (skip & 4u) != 0u);
    light_point = even_pair(id.xy, 1u);

    let hit = shoot(vec3<f32>(0.0), dir, 1e30, select(RAY_FLAG_CULL_BACK_FACING, RAY_FLAG_NONE, debug == 2u) | select(0u, 1u, (skip & 8192u) != 0u), MASK_SOLID | MASK_CUT | MASK_CUT_OFF, 0.0);
    let guides = (trace.flags & 32u) != 0u;
    // (In front of the sky too.)
    let at = id.y * trace.width + id.x;
    if (!hit.found) {
        met[at].record = NO_RECORD;
        textureStore(out_direct, id.xy, vec4<f32>(0.0));
        textureStore(out_guide, id.xy, vec4<f32>(0.0));
        textureStore(out_motion, id.xy, vec4<f32>(0.0));
        textureStore(out_shade, id.xy, vec4<f32>(1.0, 0.0, 0.0, 0.0));
        textureStore(out_highlight, id.xy, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        if (guides) {
            // (The sky, drawn as it is. Its albedo is made the colour drawn there once that is
            // known, where the specular albedo has no alpha: see `sky_albedo.wgsl`.)
            textureStore(out_albedo, id.xy, vec4<f32>(1.0));
            textureStore(out_specular_albedo, id.xy, vec4<f32>(0.0));
            textureStore(out_normal_roughness, id.xy, vec4<f32>(0.0, 0.0, 1.0, 1.0));
        }
        return;
    }
    let colored = pt_plain == 0u && (debug == 6u || guides) && (skip & 1024u) == 0u;
    wants_before = true;
    let s = surface(hit.record, hit.prim, hit.bary, dir, hit.t * trace.pixel_angle, colored);
    wants_before = false;
    // (No further than the pictures can say: see `TRACED_FARTHEST`. The game's normal, not the
    // relief's: the denoiser tells one surface from another by it.)
    textureStore(out_guide, id.xy, vec4<f32>(s.normal, min(-s.position.z, TRACED_FARTHEST)));
    // (Before anything else is shaded, which changes `rec`.)
    let stuff = material_at(s, hit.prim, hit.bary, dir, hit.t * trace.pixel_angle);
    // What it is made of shows in its light (not in the views of other things).
    let made_of = stuff.told && (debug == 0u || debug == 14u);
    let facing = max(dot(stuff.normal, -dir), LEAST_FACING);
    // What its diffuse light keeps: a metal smooth enough to mirror has none, and what any
    // surface reflects is not there to be scattered.
    let keeps = diffuse_keeps(stuff, facing);
    if (guides) {
        var reflects = select(vec3<f32>(0.0), fresnel(dot(s.normal, -dir)) * s.shine, s.shiny);
        var albedo = select(vec3<f32>(1.0), to_linear(s.color.rgb), colored);
        var normal_roughness = vec4<f32>(s.normal, select(1.0, sqrt(ROUGHNESS2), s.shiny));
        if (made_of) {
            reflects = reflects_of_around(head_on_of(stuff), stuff.roughness, facing);
            albedo *= keeps;
            normal_roughness = vec4<f32>(stuff.normal, stuff.roughness);
        }
        textureStore(out_albedo, id.xy, vec4<f32>(albedo, 1.0));
        textureStore(out_specular_albedo, id.xy, vec4<f32>(reflects, 1.0));
        textureStore(out_normal_roughness, id.xy, normal_roughness);
    }
    let given = s.clockwise != turned();
    // Where the surface was: through the viewport from the picture before's clip space, plus
    // that picture's shift (its pixel there saw it shifted so), from this pixel.
    var motion = vec4<f32>(0.0);
    if (s.known && s.before.z > 0.0) {
        let view = vec2<f32>(trace.view_w, trace.view_h);
        let was = vec2<f32>(trace.view_x, trace.view_y) + (s.before.xy / s.before.z * 0.5 + 0.5) * view
            + vec2<f32>(trace.jitter_before_x, trace.jitter_before_y) * 0.5 * view;
        motion = vec4<f32>(was - (vec2<f32>(id.xy) + 0.5), min(s.before.z, TRACED_FARTHEST), 1.0);
    }
    textureStore(out_motion, id.xy, motion);

    if ((skip & 2048u) != 0u) {
        shadow_reach = 0.0;
    }
    // What gives light of its own (see `cs_material`) is not shaded: lit as in the open, where the
    // parts add up to all of its colour, with no ray sent where all of it is.
    let emit = emits[hit.record].whole.x;
    if (emit >= 0.999) {
        shadow_reach = 0.0;
    }
    not_by = select(NO_RECORD, hit.record, (rec.flags & 128u) != 0u);
    leaving = s.face;
    main_light = vec3<f32>(0.0);
    // (The relief of what the game does not light shows a fifth as much in the lights' part: its
    // light is baked into its colours, by lights that are not the scene's, and the main light's
    // part has been at least `KEY_LEAST` of it since the level's own surfaces were shaded: with
    // half, a boulder's lit side was all crinkles with a hard edge where its shadow began.)
    relief = Relief(made_of, stuff.normal, select(0.2, 1.0, s.lit), stuff.roughness * stuff.roughness, head_on_of(stuff));
    relieved = Relieved();
    let here = shares(s, -dir, hit.record);
    relief.wanted = false;
    leaving = vec3<f32>(0.0);
    // What the surface is made of does to its light, for the denoiser's last pass (see
    // `out_shade`): the relief, what its diffuse light keeps, its hollows (where the game
    // lights it: the light baked into the others has theirs), and its highlights.
    var shade = vec4<f32>(1.0, 0.0, 0.0, 0.0);
    var highlight = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if (made_of) {
        // (Texels that give light of their own are not shaded: lit as in the open, or as much
        // more as makes them their own colour where the game's lights are dim.)
        let own = stuff.light;
        let as_open = select(1.0, clamp(1.0 / max(luminance(here.open), 1e-3), 1.0, 1.5), s.lit);
        shade = vec4<f32>(keeps * relieved.shade.x * (1.0 - own), keeps * relieved.shade.y * (1.0 - own) + own * as_open, relieved.shade.zw);
        highlight = vec4<f32>(at_most(relieved.highlight, MOST_LIGHT) * (1.0 - own), keeps * relieved.around * select(1.0, stuff.hollows, s.lit) * (1.0 - own));
        // (A draw that gives light of its own in part, see `emit` below, is lit as in the open
        // by as much: that part has no relief and no highlights.)
        shade = vec4<f32>(mix(shade.xy, vec2<f32>(keeps, 0.0), emit), shade.zw);
        highlight = vec4<f32>(highlight.rgb * (1.0 - emit), highlight.a);
    }
    textureStore(out_shade, id.xy, shade);
    textureStore(out_highlight, id.xy, highlight);
    let around = vec3<u32>(round(clamp(here.around, vec3<f32>(0.0), vec3<f32>(1.0)) * 1023.0));
    met[at] = Met(hit.record, hit.prim, pack2x16unorm(hit.bary), around.x | (around.y << 10u) | (around.z << 20u), hit.t);

    // (One pixel in 64: how much of its light in the open reaches it, of what may. Not of what
    // gives light of its own, which no ray was sent for.)
    if ((id.x & 7u) == 3u && (id.y & 7u) == 3u && emit < 0.999) {
        let may = luminance(vec3<f32>(1.0) - here.around);
        // (Not what is turned from them all, nor what is shaded by its own turn from the main
        // light: see `KEY_LEAST`.)
        if (may > 0.05 && here.turned > 0.95) {
            atomicAdd(&openness.lit, u32(round(clamp(luminance(here.direct) / may, 0.0, 1.0) * 255.0)));
            atomicAdd(&openness.seen, 1u);
        }
        // (And whether it is under the sky: see `ROOF`.)
        if (dot(main_light, s.face) > 0.0) {
            seed = pcg(id.x + pcg(id.y + pcg(trace.frame)));
            let up = cone_dir(main_light, 1.0, vec2<f32>(rand(), rand()));
            if (dot(up, s.face) > 0.0) {
                // (Not past the camera's plane, where the main light's shadow rays end too: see
                // `direct_light`. On the world maps the clouds all round the camera, behind it,
                // took the map for under a roof, and its shadows were lifted as a cave's.)
                let leaves = s.lifted + s.face * ray_offset(s.position);
                var reach = 1e30;
                if (((trace.flags >> 8u) & 16384u) == 0u && up.z > 0.0 && leaves.z < 0.0) {
                    reach = -leaves.z / up.z;
                }
                var sees: ray_query;
                rayQueryInitialize(&sees, scene, RayDesc(RAY_FLAG_TERMINATE_ON_FIRST_HIT | RAY_FLAG_CULL_NO_OPAQUE, MASK_SOLID, 0.0, reach, leaves, up));
                rayQueryProceed(&sees);
                atomicAdd(&openness.sky, select(0u, 1u, rayQueryGetCommittedIntersection(&sees).kind == RAY_QUERY_INTERSECTION_NONE));
                atomicAdd(&openness.rays, 1u);
            }
        }
    }

    // (In the open the lights' part is all that the light from around leaves: see `shares`.)
    var direct = mix(here.direct, max(vec3<f32>(1.0) - here.around, here.direct), emit);
    switch debug {
        case 1u: {
            direct = s.normal * 0.5 + 0.5;
        }
        case 2u: {
            // Whether the ray tracer takes the triangles that look clockwise, as `cs_scene` gave
            // them, for front faces: green where it does, red where not.
            direct = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), hit.front == given);
        }
        case 3u: {
            let k = pcg(hit.record);
            direct = vec3<f32>(f32(k & 255u), f32((k >> 8u) & 255u), f32((k >> 16u) & 255u)) / 255.0;
        }
        case 5u, 9u: {
            direct = vec3<f32>(0.0);
        }
        case 6u: {
            direct = to_linear(s.color.rgb);
        }
        case 8u: {
            // Red where a surface counts as shiny.
            direct = select(vec3<f32>(0.0), vec3<f32>(0.25, 0.0, 0.0), s.shiny);
        }
        case 10u, 11u, 12u, 13u: {
            // (`cs_bounce` shows these.)
            direct = vec3<f32>(0.0);
        }
        default: {}
    }
    textureStore(out_direct, id.xy, vec4<f32>(direct, 1.0));
}

// The layer seen through (see `see_through_light`) is traced for one pixel in four (every second
// place each way: `cs_layer`), and for the others only where the traced pixels round them do not
// agree (`cs_layer_pick` picks them, `cs_layer_fix` traces them): the raster pass gathers the
// light of the others from the pixels round each (`traced_light` in uber.wgsl). Traced for every
// pixel, the layer was 0.8 to 3.2 ms of a picture of Cosmic Cove's pool on a Radeon RX 7900 XT;
// traced for every fourth alone, a surface seen edge-on (the pool's far shore) was further off
// from one row to the next than the gather takes for one surface, so the rows between were lit as
// in the open, a dashed line of light, and so were the pixels round what stands in the water.
const LAYER_STEP: u32 = 2u;
// The words of `layer_work` before the traced pixels' results (the first four are told below; the
// rest are for counts a shader made to find what to pick, see `SB4_PT_LAYER` in trace.rs), and the
// words of each.
const LAYER_HEAD: u32 = 16u;
const LAYER_WORDS: u32 = 8u;
// How far the light, and what it reflects, of the traced pixels round one pixel may differ, at the
// most in any colour, for it to be gathered from them (0-1: the edge of a shadow on the water, of
// a reflection, lies between them where they do).
const LAYER_LIGHT_STEP: f32 = 0.05;
const LAYER_SHINE_STEP: f32 = 0.05;

fn layer_across() -> u32 {
    return (trace.width + 1u) / 2u;
}

fn layer_down() -> u32 {
    return (trace.height + 1u) / 2u;
}

// Where the result of the traced pixel `c` (a place in the quarter of the pixels) is in `layer_work`.
fn layer_result_at(c: vec2<u32>) -> u32 {
    return LAYER_HEAD + (c.y * layer_across() + c.x) * LAYER_WORDS;
}

// Where the list of the pixels picked is.
fn layer_list_at() -> u32 {
    return LAYER_HEAD + layer_across() * layer_down() * LAYER_WORDS;
}

// How far in front of the camera what the pixel's first surface is lies, 1e30 where it is the sky.
fn solid_depth(p: vec2<u32>) -> f32 {
    let m = met[p.y * trace.width + p.x];
    if (m.record == NO_RECORD) {
        return 1e30;
    }
    let ndc = (vec2<f32>(p) + 0.5 - vec2<f32>(trace.view_x, trace.view_y)) / vec2<f32>(trace.view_w, trace.view_h) * 2.0 - 1.0
        - vec2<f32>(trace.jitter_x, trace.jitter_y);
    return m.t / length(vec3<f32>((ndc.x + trace.p1) / trace.p0, (-ndc.y + trace.p3) / trace.p2, -1.0));
}

// Traces the layer at the pixel `p` and stores it; where `keep`, for the others to be told whether
// they agree with it (see `layer_disagrees`). What the surface seen through reflects has alpha -1
// where it reflects nothing: not traced is 0.
fn trace_layer(p: vec2<u32>, keep: bool) {
    let first = met[p.y * trace.width + p.x];
    let dir = camera_ray(p);
    let layer = see_through_light(dir, select(first.t, 1e30, first.record == NO_RECORD));
    var shine = see_through_shine;
    if (shine.a <= 0.0) {
        shine = vec4<f32>(0.0, 0.0, 0.0, -1.0);
    }
    textureStore(out_see_through, p, layer);
    textureStore(out_see_through, vec2<u32>(p.x + trace.width, p.y), shine);
    if (keep) {
        let at = layer_result_at(p / LAYER_STEP);
        atomicStore(&layer_work[at], bitcast<u32>(layer.a));
        atomicStore(&layer_work[at + 1u], see_through_records.x);
        atomicStore(&layer_work[at + 2u], see_through_records.y);
        atomicStore(&layer_work[at + 3u], pack2x16float(layer.rg));
        atomicStore(&layer_work[at + 4u], pack2x16float(vec2<f32>(layer.b, shine.r)));
        atomicStore(&layer_work[at + 5u], pack2x16float(shine.gb));
        // (How far the sheet that reflects is, 0 where there is none.)
        atomicStore(&layer_work[at + 6u], bitcast<u32>(max(see_through_shine.a, 0.0)));
        atomicStore(&layer_work[at + 7u], bitcast<u32>(solid_depth(p)));
    }
}

// The layer seen through for the pixel at every `LAYER_STEP`th place each way, at the distance
// `cs_direct` found its first surface. (A pass of its own, so that each group of threads is all
// of pixels that need it: among all the pixels, the few that were traced cost as much as them all,
// a group taking as long as the longest ray in it.) It also begins the list of the pixels to trace
// again (`cs_layer_pick`), and gives the others no layer for the raster pass, which they are given
// from the pixels round them if they are not traced.
@compute @workgroup_size(8, 8)
fn cs_layer(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x == 0u && id.y == 0u) {
        // (The number picked, and the groups of the dispatch that traces them.)
        atomicStore(&layer_work[0], 0u);
        atomicStore(&layer_work[1], 0u);
        atomicStore(&layer_work[2], 1u);
        atomicStore(&layer_work[3], 1u);
    }
    let p = id.xy * LAYER_STEP;
    if (p.x >= trace.width || p.y >= trace.height) {
        return;
    }
    let skip = trace.flags >> 8u;
    if ((skip & 1u) != 0u || (trace.flags & 64u) == 0u) {
        return;
    }
    shadow_mask = select(MASK_SCENE, MASK_SOLIDS, (skip & 4u) != 0u);
    light_point = vec2<f32>(0.5);
    trace_layer(p, true);
    for (var k = 1u; k < LAYER_STEP * LAYER_STEP; k++) {
        let q = p + vec2<u32>(k % LAYER_STEP, k / LAYER_STEP);
        if (q.x < trace.width && q.y < trace.height) {
            textureStore(out_see_through, q, vec4<f32>(0.0));
            textureStore(out_see_through, vec2<u32>(q.x + trace.width, q.y), vec4<f32>(0.0));
        }
    }
}

// Whether the layer is to be traced at the pixel `q`, which `cs_layer` did not trace: when the
// traced pixels round it (two beside it, or four) differ in what they found, or the pixel's own
// first surface may be one that lies where the layer does.
// They differ by the draw they met, the sheet that shows a copy of the screen, whether there is
// anything, how far it and the sheet that reflects are in front of the camera (more than the raster
// pass gathers over: the slope of a surface seen edge-on), its light and what it reflects.
fn layer_disagrees(q: vec2<u32>) -> bool {
    let across = layer_across();
    let down = layer_down();
    let base = q / LAYER_STEP;
    let wide = (q.x % LAYER_STEP) != 0u;
    let tall = (q.y % LAYER_STEP) != 0u;
    var n = 0u;
    var found = 0u;
    var shined = 0u;
    var a_lo = 1e30;
    var a_hi = 0.0;
    var light_lo = vec3<f32>(1e30);
    var light_hi = vec3<f32>(-1e30);
    var shine_lo = vec3<f32>(1e30);
    var shine_hi = vec3<f32>(-1e30);
    var sheet_lo = 1e30;
    var sheet_hi = 0.0;
    var records = vec2<u32>(0u);
    var same = true;
    var nearest_solid = 1e30;
    for (var k = 0u; k < 4u; k++) {
        let o = vec2<u32>(k & 1u, k >> 1u);
        let c = base + o;
        if ((o.x == 1u && !wide) || (o.y == 1u && !tall) || c.x >= across || c.y >= down) {
            continue;
        }
        let at = layer_result_at(c);
        let a = bitcast<f32>(atomicLoad(&layer_work[at]));
        let mine = vec2<u32>(atomicLoad(&layer_work[at + 1u]), atomicLoad(&layer_work[at + 2u]));
        let lr = unpack2x16float(atomicLoad(&layer_work[at + 3u]));
        let lb = unpack2x16float(atomicLoad(&layer_work[at + 4u]));
        let sg = unpack2x16float(atomicLoad(&layer_work[at + 5u]));
        if (n == 0u) {
            records = mine;
        } else if (any(mine != records)) {
            same = false;
        }
        n++;
        if (a > 0.0) {
            found++;
            a_lo = min(a_lo, a);
            a_hi = max(a_hi, a);
            let light = vec3<f32>(lr, lb.x);
            light_lo = min(light_lo, light);
            light_hi = max(light_hi, light);
        }
        let sheet = bitcast<f32>(atomicLoad(&layer_work[at + 6u]));
        if (sheet > 0.0) {
            shined++;
            sheet_lo = min(sheet_lo, sheet);
            sheet_hi = max(sheet_hi, sheet);
            let shine = vec3<f32>(lb.y, sg);
            shine_lo = min(shine_lo, shine);
            shine_hi = max(shine_hi, shine);
        }
        nearest_solid = min(nearest_solid, bitcast<f32>(atomicLoad(&layer_work[at + 7u])));
    }
    if (!same || (found != 0u && found != n) || (shined != 0u && shined != n)) {
        return true;
    }
    if (shined == n && any(shine_hi - shine_lo > vec3<f32>(LAYER_SHINE_STEP))) {
        return true;
    }
    // (Water or ice with nothing else to see through, seen edge-on: only its own distance says that
    // the rows round this one are too far from it for the raster pass to gather from, which left
    // every second row near the far shore with no reflection.)
    if (shined == n && sheet_hi - sheet_lo > ((sheet_lo + sheet_hi) * 0.5 * 0.03 + 0.5) * 0.5) {
        return true;
    }
    let w = solid_depth(q);
    if (found == n) {
        let mid = (a_lo + a_hi) * 0.5;
        // (What the raster pass gathers over: see `traced_light`.)
        let near = mid * 0.03 + 0.5;
        if (a_hi - a_lo > near * 0.5 || any(light_hi - light_lo > vec3<f32>(LAYER_LIGHT_STEP))) {
            return true;
        }
        // The layer lies in front of what the pixel shows, or it does not, and then it has none
        // (nothing was traced for it, which is right): within a gather's reach of what the pixel
        // shows, which of the two it is cannot be told from the traced pixels.
        return w < mid + near && w >= mid - near;
    }
    // None round it: but they looked as far as what each of them shows, and the pixel may show
    // what is further.
    return nearest_solid < w - (w * 0.03 + 0.5);
}

var<workgroup> picked_count: atomic<u32>;
var<workgroup> picked_base: u32;

// Picks the pixels the layer is traced for, after `cs_layer`: those that `layer_disagrees` about,
// a thread for each four pixels (a group of 16 by 16), put in `layer_work`'s list by the group in
// one run, and the groups of `cs_layer_fix` made as many as they need. (Each thread keeps its own
// until the run has its place.)
@compute @workgroup_size(8, 8)
fn cs_layer_pick(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let skip = trace.flags >> 8u;
    let on = (skip & 1u) == 0u && (trace.flags & 64u) != 0u;
    if (local == 0u) {
        atomicStore(&picked_count, 0u);
    }
    workgroupBarrier();
    let p = id.xy * LAYER_STEP;
    // The pixels this thread picks, three at most, and their places in the group's run.
    var codes = vec3<u32>(0u);
    var places = vec3<u32>(0u);
    var mine = 0u;
    if (on && p.x < trace.width && p.y < trace.height) {
        for (var k = 1u; k < LAYER_STEP * LAYER_STEP; k++) {
            let q = p + vec2<u32>(k % LAYER_STEP, k / LAYER_STEP);
            if (q.x < trace.width && q.y < trace.height && layer_disagrees(q)) {
                places[mine] = atomicAdd(&picked_count, 1u);
                codes[mine] = q.y * trace.width + q.x;
                mine++;
            }
        }
    }
    workgroupBarrier();
    let n = atomicLoad(&picked_count);
    if (local == 0u && n > 0u) {
        let first = atomicAdd(&layer_work[0], n);
        picked_base = first;
        // (No more groups than every card takes: what is past them stays untraced, and is given
        // the layer of the pixels round it.)
        atomicMax(&layer_work[1], min((first + n + 63u) / 64u, 65535u));
    }
    workgroupBarrier();
    let list = layer_list_at() + picked_base;
    for (var i = 0u; i < mine; i++) {
        atomicStore(&layer_work[list + places[i]], codes[i]);
    }
}

// The layer for the pixels `cs_layer_pick` picked, a thread each, packed so that every group of
// threads is all of pixels that need it.
@compute @workgroup_size(64)
fn cs_layer_fix(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= atomicLoad(&layer_work[0])) {
        return;
    }
    let code = atomicLoad(&layer_work[layer_list_at() + id.x]);
    let p = vec2<u32>(code % trace.width, code / trace.width);
    let skip = trace.flags >> 8u;
    shadow_mask = select(MASK_SCENE, MASK_SOLIDS, (skip & 4u) != 0u);
    light_point = vec2<f32>(0.5);
    trace_layer(p, false);
}

// The light from around, the game's glows and what shiny surfaces reflect, for one pixel of each
// `trace.rate` by `trace.rate`, at what `cs_direct` found it shows.
//
// The light from around: a path bouncing off diffuse surfaces. Where it leaves into the open,
// the light is the game's ambient light (all of it: the light from around, in a closed room
// too); a surface it meets gives that light as much as it is lit itself (as a part of its
// own light in the open: a wall in shadow gives less) and a little of its colour, and what
// stands close takes some of it. (Taken as light, what a surface meets came out much darker
// than the game draws it in closed rooms and narrow places, the walls giving less than the
// game's ambient light, which counts them already.)
@compute @workgroup_size(8, 8)
fn cs_bounce(@builtin(global_invocation_id) id: vec3<u32>) {
    let p = id.xy * trace.rate + vec2<u32>(trace.phase % trace.rate, trace.phase / trace.rate);
    if (p.x >= trace.width || p.y >= trace.height) {
        // (Past the picture's edge, where its size is odd: none. The two pictures are as small
        // as what is traced for them: a thread of the last group may be past theirs.)
        if (all(id.xy < textureDimensions(out_around))) {
            textureStore(out_around, id.xy, vec4<f32>(0.0));
            textureStore(out_specular, id.xy, vec4<f32>(0.0));
        }
        return;
    }
    let hit = met[p.y * trace.width + p.x];
    if (hit.record == NO_RECORD) {
        textureStore(out_around, id.xy, vec4<f32>(0.0));
        textureStore(out_specular, id.xy, vec4<f32>(0.0));
        return;
    }
    seed = pcg(p.x + pcg(p.y + pcg(trace.frame)));
    let dir = camera_ray(p);
    let debug = trace.flags & 15u;
    let skip = trace.flags >> 8u;
    let bary = unpack2x16unorm(hit.bary);
    let around = vec3<f32>(vec3<u32>(hit.around, hit.around >> 10u, hit.around >> 20u) & vec3<u32>(1023u)) / 1023.0;
    // What gives light of its own (see `cs_material`) is lit as in the open, where the light from
    // around is all of the ambient light's part: no path is sent from where all of it is such.
    let emit = emits[hit.record].whole.x;
    if (emit >= 0.999 && debug == 0u) {
        textureStore(out_around, id.xy, vec4<f32>(around, 1.0));
        textureStore(out_specular, id.xy, vec4<f32>(0.0, 0.0, 0.0, 1.0));
        return;
    }
    let s = surface(hit.record, hit.prim, bary, dir, 0.0, false);
    var ambient = s.ambient;
    let width = length(s.position) * trace.pixel_angle;
    // (Before anything else is shaded, which changes `rec`.)
    let stuff = material_at(s, hit.prim, bary, dir, width);
    if (stuff.told && !s.lit && trace.light_record != NO_RECORD) {
        // (What it reflects of the open is the scene's ambient light, as `shares` has it: its
        // own is a colour of its draw's that lights nothing.)
        use_record(trace.light_record);
        ambient = to_linear(rgba(xr(select(0x0Bu, 0x0Au, chan_has_lights(sp_chan(0u))))).rgb);
        use_record(hit.record);
    }
    shadow_mask = select(MASK_SOLIDS, MASK_SOLID, (skip & 16u) != 0u);
    shadow_reach = select(select(1e30, OPEN_DISTANCE, (skip & 64u) != 0u), 0.0, (skip & 128u) != 0u);
    let origin = s.lifted + s.face * ray_offset(s.position);
    not_by = select(NO_RECORD, hit.record, (rec.flags & 128u) != 0u);

    // The light of the game's glows near it (see `glow_light_to`) and of the surfaces that glow (see
    // below): a light of its own, on top of the game's, which its colour multiplies.
    var glow = vec3<f32>(0.0);
    // (And of what gives light of its own: see `given_light_to`. The paths below leave its light at
    // their first surface to it.)
    let given = (skip & 2u) == 0u;
    // (The shadow ray of both from one place: see `Lighter`.)
    for (var k = 0u; k < 2u; k++) {
        var lighter = no_lighter();
        if (k == 0u && given && (trace.flags & 128u) != 0u) {
            lighter = glow_light_to(s, origin, width);
        } else if (k == 1u && given) {
            lighter = given_light_to(s, origin, GIVEN_TRIES);
        }
        glow += shadowed(lighter, s);
    }
    var glows_met = vec3<f32>(0.0);
    // What a surface the pack tells of reflects of the light around it where it is too rough to
    // mirror it (see `mirrors`): found along the first way the first path takes, weighed by how
    // much a surface as rough reflects from there towards the camera (`highlight_of`) over how
    // likely that way was. No ray of its own. A stone floor seen at a grazing angle shows the
    // light of what stands over it, blurred, as a real one does; head on, hardly. Not a metal's,
    // whose diffuse light stands for it (see `diffuse_keeps`); less in its hollows.
    var sheen = vec3<f32>(0.0);
    var sheen_part = 0.0;
    var seen_facing = 1.0;
    if (stuff.told) {
        seen_facing = max(dot(stuff.normal, -dir), LEAST_FACING);
        sheen_part = (1.0 - mirrors(stuff.roughness)) * (1.0 - stuff.metallic) * hollows_keep(seen_facing, stuff.hollows, stuff.roughness) * (1.0 - emit);
    }
    // (Past the first surface's own shadow rays, what is cut out does not shade the light.)
    shadow_flags = RAY_FLAG_CULL_NO_OPAQUE;
    // The average of `trace.paths` paths (one, unless `SB4_PT_PATHS` says more: a development
    // aid), each its own way from the surface.
    var diffuse = vec3<f32>(0.0);
    let paths = clamp(trace.paths, 1u, 4u);
    for (var path = 0u; path < paths; path++) {
        var glowing = vec3<f32>(0.0);
        // (The light of the surface's own lights is `cs_direct`'s.)
        var light = vec3<f32>(0.0);
        var weight = around;
        var from_here = origin;
        var near = s.near;
        var n = s.normal;
        var face = s.face;
        var spread = width;
        // (The ends the path could have taken where it went on by chance, and how much more what it
        // finds past them counts for, those chances: see below.)
        var settled = vec3<f32>(0.0);
        var keep = 1.0;
        // (And how the last surface met is lit, as a part of the open light.)
        var lit_there = vec3<f32>(1.0);
        // (What the surfaces met so far give back of the light that falls on them: their colours.)
        var carried = vec3<f32>(1.0);
        for (var bounce = 0u; bounce < trace.bounces; bounce++) {
            // Past its first surface, a path goes on only by chance (`ROULETTE`) where that surface
            // is lit much as in the open, or the light from around counts for little, and ends as
            // in the open otherwise. What one that goes on finds past that end is counted the more
            // for it: an end as in the open is near what the path finds there (unlike one that
            // gives nothing, the others carrying all of it), so there is little noise and little
            // for `MOST_RATIO` to cut. In a closed room, where it matters, a path always goes on.
            // (The second bounce took a sixth of the frame.) (Past each surface after the first, as
            // the light it carries grows less: a path of four bounces went on through all of them.)
            // `settled` and `keep` add up the ends taken and the chances: an end here gives
            // `settled + keep * (light + weight)`.
            if (bounce >= 1u && (skip & 256u) == 0u) {
                let chance = clamp(luminance(weight * abs(vec3<f32>(1.0) - lit_there)) * ROULETTE, ROULETTE_LEAST, 1.0);
                if (chance < 1.0) {
                    if (rand() >= chance) {
                        break;
                    }
                    settled += keep * (light + weight) * (1.0 - 1.0 / chance);
                    keep /= chance;
                }
            }
            // (The first bounce's way is the one that counts for most of the noise: evenly spread.)
            var by = vec2<f32>(0.0);
            if (bounce == 0u) {
                by = even_pair(id.xy, 2u + path);
            } else {
                by = vec2<f32>(rand(), rand());
            }
            var d = cosine_dir(n, by);
            if (dot(d, face) <= 0.0) {
                d = d - 2.0 * dot(d, face) * face;
            }
            // (Through what is seen through: grass cards and smoke hide no light from around.)
            let h = shoot_off(from_here, d, OPEN_DISTANCE, select(RAY_FLAG_NONE, RAY_FLAG_CULL_NO_OPAQUE, bounce > 0u), select(MASK_SOLIDS, MASK_SOLID, (skip & 32u) != 0u), spread, near);
            let sheen_here = path == 0u && bounce == 0u && sheen_part > 0.0;
            // (How much of what is that way the surface reflects to the camera: see `sheen`.)
            var sheen_by = vec3<f32>(0.0);
            if (sheen_here) {
                sheen_by = sheen_part * highlight_of(stuff.normal, -dir, d, stuff.roughness * stuff.roughness, vec3<f32>(0.04)) / max(dot(n, d), 0.05);
            }
            if (!h.found) {
                // (Nothing near that way: as a reflection that meets nothing, see `light_along`.)
                if (sheen_here) {
                    sheen = sheen_by * (sky(d) + ambient * END_AMBIENT);
                }
                break;
            }
            weight *= mix(NEAR_KEEP, 1.0, smoothstep(0.0, NEAR_DISTANCE, h.t));
            // A diffuse bounce spreads the cone wide: the textures there are seen blurred.
            spread = spread + h.t * 0.5;
            // Its colour tints the light a little, at every surface the path meets: a red wall
            // makes the floor by it redder, and the wall a little the floor's colour again. (Only
            // for the first surface once, when the game's vertex work was done for each colour:
            // past it, the colours took a fifth of the frame.)
            // A surface that gives light of its own (see `cs_material`): its colour where a path
            // meets it is that light (an orange patch of lava lights what is over it orange, the
            // dark crust beside it hardly), with what the game's glows on it add on the whole, and
            // it gives none of the light from around on: what lies under lava's glow is lit by
            // the lava, not by the sky the lava hides. (No ray is sent for the shadows on it: it
            // has none.) Less so towards the end of the path's reach, past which it meets nothing:
            // lava that came within it lit all at once.
            let gives = emits[h.record].whole.x * (1.0 - smoothstep(0.7, 1.0, h.t / OPEN_DISTANCE));
            let t = surface(h.record, h.prim, h.bary, d, spread, (skip & 512u) == 0u);
            let c = to_linear(t.color.rgb);
            let reach = shadow_reach;
            if (gives >= 0.999) {
                shadow_reach = 0.0;
            }
            light_point = vec2<f32>(rand(), rand());
            let there = shares(t, -d, h.record);
            shadow_reach = reach;
            // A surface the game does not light that is brighter than all the light that reaches it
            // (a lit window) glows too, by its own colour there: what it shows past that light is
            // its own, and lights what is near it as the game's glows do. (Its colour is the light
            // it gives: no surface gives back more than it is given. But a level's light is baked
            // into its colours, and the game's lights do not show all of it: only what is past
            // `GLOW_FROM` counts.) By a path's first surface alone, as its light is found by chance.
            var own = vec3<f32>(0.0);
            if (!t.lit) {
                // (What `given_light_to` lit the first surface by, all of it, is not counted again
                // where its path meets it by chance; nor taken for a lit window.)
                // (As `cs_material_end` lists them: a share, 0-1, not a glow's mark.)
                let listed = given && emits[h.record].whole.x > 0.0 && emits[h.record].whole.x <= 1.0;
                if (bounce > 0u || !listed) {
                    own = (c + to_linear(emits[h.record].glows.xyz)) * (gives * EMIT_GAIN);
                }
                if (bounce == 0u && !listed) {
                    own = max(own, max(max(c - max(there.open, vec3<f32>(GLOW_FROM)), vec3<f32>(0.0)), c * (0.5 * glows_by_color(c))));
                }
            }
            // And the texels its material says give light of their own (a lamp's glass, the
            // cracks of a crust), whether the game lights the surface or not.
            if ((records[h.record].material[1] & 0x20000000u) != 0u) {
                use_record(h.record);
                own = max(own, c * (texel_light(h.prim, h.bary) * EMIT_GAIN));
            }
            // (Past the first surface, by what those before it give back, and as much more as
            // the path that came this far by chance counts for: see `keep`.)
            glowing += at_most(carried * own * keep, MOST_LIGHT);
            // (What is met, as lit as it is seen: its colour by its light, as a part of its light
            // in the open, and that light where the game lights it; and its own, all of it, lava
            // that `given_light_to` lights the surface by too: that is its diffuse light, this its
            // reflection.)
            if (sheen_here) {
                var shines = own;
                if (!t.lit) {
                    shines = max(shines, (c + to_linear(emits[h.record].glows.xyz)) * (gives * EMIT_GAIN));
                }
                sheen = sheen_by * (select(c, c * there.open, t.lit) * (there.direct + there.around) * (1.0 - gives) + shines);
            }
            weight *= tint(c) * (1.0 - gives);
            carried *= min(c, vec3<f32>(1.0));
            light += weight * there.direct;
            weight *= there.around;
            lit_there = there.direct + there.around;
            if (gives >= 0.999) {
                // (Nothing of the light from around comes by way of it: the path ends, with none.)
                break;
            }
            not_by = NO_RECORD;
            from_here = t.lifted + t.face * ray_offset(t.position);
            near = t.near;
            n = t.normal;
            face = t.face;
        }
        // (Past the path's last surface, the light from around is as in the open.)
        light += weight;
        light = settled + keep * light;
        diffuse += light;
        glows_met += glowing;
    }
    // (Of the paths together, not each: one that went on by chance and met nothing counts for less
    // than none, which the others make up for.) What gives light of its own in part is lit as in
    // the open by as much.
    diffuse = mix(min(max(diffuse / f32(paths), vec3<f32>(0.0)), vec3<f32>(MOST_RATIO)), around, emit);
    glow += glows_met / f32(paths);
    shadow_flags = RAY_FLAG_NONE;
    // (Light that is added, as reflections are: a surface the game draws dark is lit by it too.)
    if (any(glow > vec3<f32>(0.0))) {
        glow *= to_linear(candidate_color(Hit(true, length(s.position), hit.record, hit.prim, bary, true), dir, 0.0).rgb);
        // (As much as its diffuse light keeps: a metal smooth enough to mirror scatters none of
        // it, it reflects it, see `light_along`.)
        if (stuff.told) {
            glow *= diffuse_keeps(stuff, seen_facing);
        }
    }

    // What the surface reflects of what is around it: one ray, and how much of its light the
    // surface reflects on the whole.
    //
    // Where the pack says what it is made of: by its roughness and its relief, a ray reflected
    // by one of the microfacets seen from here (`seen_facet`), with what such a surface
    // reflects of all the light around it (`reflects_of_around`: a metal by its colour, the rest
    // a little head on and nearly all at a grazing angle), as much as it mirrors at all
    // (`mirrors`). Its highlights are `cs_direct`'s. A ray that would go into the surface (a
    // facet turned far from its triangle) leaves it as the diffuse paths do, turned over.
    //
    // Else, where the game lights it with highlights (a specular channel: the highlights are the
    // console's own): as a smooth surface does, a little blurred.
    var specular = vec3<f32>(0.0);
    var reflects = vec3<f32>(0.0);
    var back = vec3<f32>(0.0);
    var blur = 0.0;
    if (stuff.told) {
        let facing = max(dot(stuff.normal, -dir), LEAST_FACING);
        reflects = reflects_of_around(head_on_of(stuff), stuff.roughness, facing) * mirrors(stuff.roughness) * hollows_keep(facing, stuff.hollows, stuff.roughness);
        if (luminance(reflects) > REFLECTS_LEAST) {
            let alpha = stuff.roughness * stuff.roughness;
            let tx = tangent(stuff.normal);
            let ty = bitangent(stuff.normal);
            // (Seen from over the surface, as `facing` has it: a normal the game gives a rounded
            // model may turn from the ray at its edge.)
            let facet = seen_facet(vec3<f32>(dot(-dir, tx), dot(-dir, ty), facing), alpha, even_pair(id.xy, 7u));
            back = reflect(dir, normalize(tx * facet.x + ty * facet.y + stuff.normal * facet.z));
            if (dot(back, s.face) <= 0.0) {
                back = back - 2.0 * dot(back, s.face) * s.face;
            }
            // (A rough surface's reflection takes in more of what it shows.)
            blur = 0.5 * alpha;
        }
    } else if (s.shiny) {
        back = cone_dir(reflect(dir, s.normal), GLOSS_ANGLE, even_pair(id.xy, 7u));
        reflects = select(vec3<f32>(0.0), fresnel(dot(s.normal, -dir)) * s.shine, dot(back, s.face) > 0.0);
    }
    // A reflection of less than `REFLECTS_LEAST` of the light around is not traced, and one
    // up to three times that fades in: every surface the pack tells of reflects a little, at a
    // grazing angle if not head on, and a ray for each of them, most for a hundredth of the
    // light, took a third of this pass. (Left out by the surface, not by chance from pixel to
    // pixel: the card works the pixels of a tile together, and a tile with one ray in it costs
    // as much as one with a ray for each.)
    // (Where the game says a surface shines and nothing else is told of it, all of it is traced.)
    let reflected = luminance(reflects);
    var least = 0.0;
    if (stuff.told) {
        least = REFLECTS_LEAST;
        reflects *= smoothstep(REFLECTS_LEAST, 3.0 * REFLECTS_LEAST, reflected);
    }
    if (reflected > least && (skip & 4096u) == 0u) {
        let h = shoot_off(origin, back, 1e30, RAY_FLAG_NONE, MASK_SCENE, width, s.near);
        light_point = vec2<f32>(rand(), rand());
        reflections_given = true;
        if (h.found || !s.glass) {
            specular += reflects * at_most(light_along(h, back, width + h.t * (trace.pixel_angle + blur), ambient), MOST_LIGHT);
        }
    }
    if ((skip & 4096u) == 0u) {
        specular += at_most(sheen, MOST_LIGHT);
    }

    switch debug {
        case 1u, 2u, 3u, 4u, 6u, 14u: {
            // (`cs_direct` shows these.)
            diffuse = vec3<f32>(0.0);
            specular = vec3<f32>(0.0);
        }
        case 10u: {
            // How much the surface gives light of its own (see `cs_material`), added to the
            // picture: green for all of it, blue for none.
            diffuse = vec3<f32>(0.0);
            specular = vec3<f32>(0.0, emit, 1.0 - emit) * 0.6;
        }
        case 11u: {
            // And the colour it was told by.
            diffuse = vec3<f32>(0.0);
            specular = emits[hit.record].whole.yzw;
        }
        case 12u: {
            // Which way the surface's relief faces (see `material_at`), added to the picture:
            // right, up and towards the camera as red, green and blue; dark where the pack
            // tells nothing of the surface.
            diffuse = vec3<f32>(0.0);
            specular = (stuff.normal * 0.5 + 0.5) * select(0.25, 1.0, stuff.told);
        }
        case 13u: {
            // How rough the surface is (red), how much of a metal (green), and how much light its
            // hollows keep (blue).
            diffuse = vec3<f32>(0.0);
            specular = vec3<f32>(stuff.roughness, stuff.metallic, stuff.hollows) * select(0.25, 1.0, stuff.told);
        }
        case 5u, 7u: {
            // The part of the light from around alone; no reflections.
            specular = vec3<f32>(0.0);
        }
        case 8u: {
            // The reflections alone.
            diffuse = vec3<f32>(0.0);
        }
        case 9u: {
            // The light of the game's glows alone.
            diffuse = vec3<f32>(0.0);
            specular = glow;
        }
        default: {
            specular += glow;
        }
    }
    // (Nothing that is no number, of a triangle with no area or a glow with none: what is kept
    // of the light from one picture to the next would hold it, and spread it, for as long as the
    // pixel keeps any.)
    diffuse = select(vec3<f32>(0.0), diffuse, all(diffuse >= vec3<f32>(0.0)) && all(diffuse < vec3<f32>(1e4)));
    specular = select(vec3<f32>(0.0), specular, all(specular >= vec3<f32>(0.0)) && all(specular < vec3<f32>(1e4)));
    textureStore(out_around, id.xy, vec4<f32>(diffuse, 1.0));
    textureStore(out_specular, id.xy, vec4<f32>(specular, 1.0));
}
