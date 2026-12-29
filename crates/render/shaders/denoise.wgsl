// The path tracer's denoiser (see trace.rs): the light traced, a ray or so for each pixel and, for
// the light from around, one pixel in four each picture, made smooth and whole.
//
// The two kinds of light are treated as what they are:
// - The game's lights (`direct`) are traced for every pixel of every picture, and only the soft
//   edges of their shadows have any noise. What is kept of the pictures before is held within
//   what the pixels round it show now (`cs_temporal`), so it smooths those edges and nothing else:
//   a shadow is where it is now, with none of the one before left behind.
// - The light from around (and reflections and glows) is one random path's: it is gathered over
//   many pictures where the same surface was seen then, and then smoothed over the pixels round it
//   that show the same surface, as much as it still varies (`cs_filter`, steps of growing width).
//   This is the way of SVGF (Schied and others 2017, "Spatiotemporal Variance-Guided Filtering"),
//   with the last picture's light taken from its first step, as it has it, and these things other:
//   a pixel not traced this picture takes the light of those traced round it; the same surface is
//   told by how far a place is off the plane of the other, not by how much further it is from the
//   camera (a floor or a ledge seen at a slant is much further a pixel on, and found nothing like
//   it: it stayed grainy); and where the light has changed, the pictures before count for less.
//
// `cs_finish` puts the two together for the raster pass.

struct Denoise {
    width: u32,
    height: u32,
    // The filter's step: its taps are 1 << step pixels apart.
    step: u32,
    // Bit 0: nothing of the frames before (the first, or a cut); bit 1: not denoised, the light
    // shown as traced.
    flags: u32,
    // Which pixels the light from around was traced for (see pathtrace.wgsl's `Trace`).
    rate: u32,
    phase: u32,
    spare0: u32,
    spare1: u32,
    // From a pixel to its place in eye space, a unit in front of the camera: across, x and y
    // (`p.x * ray.x + ray.y`), and down (`p.y * ray.z + ray.w`).
    ray: vec4<f32>,
}

var<immediate> dn: Denoise;

// What a pass reads (its notes say which pictures they are) and writes.
@group(0) @binding(0) var in0: texture_2d<f32>;
@group(0) @binding(1) var in1: texture_2d<f32>;
@group(0) @binding(2) var in2: texture_2d<f32>;
@group(0) @binding(3) var in3: texture_2d<f32>;
@group(0) @binding(4) var in4: texture_2d<f32>;
@group(0) @binding(5) var in5: texture_2d<f32>;
@group(0) @binding(6) var in6: texture_2d<f32>;
@group(0) @binding(7) var in7: texture_2d<f32>;
@group(0) @binding(8) var in8: texture_2d<f32>;
@group(0) @binding(9) var in9: texture_2d<f32>;
@group(0) @binding(10) var out0: texture_storage_2d<rgba16float, write>;
@group(0) @binding(11) var out1: texture_storage_2d<rgba16float, write>;
@group(0) @binding(12) var out2: texture_storage_2d<rgba16float, write>;
@group(0) @binding(13) var out3: texture_storage_2d<rgba16float, write>;

// The most frames the light from around is gathered over, and the fewest where it has changed.
const MOST_HISTORY: f32 = 48.0;
const LEAST_HISTORY: f32 = 5.0;
// The most the soft edges of shadows are.
const MOST_SHADOW_HISTORY: f32 = 10.0;
// At least this part of each frame's goes in the moments, which the light's variance is from.
const LEAST_MOMENTS_PART: f32 = 0.1;

// How alike two surfaces must be to share light: how far one's place may be off the other's plane
// (a part of its distance from the camera), and the light's brightness (a number of its standard
// deviations).
const PLANE_PART: f32 = 0.004;
const LIGHT_SIGMA: f32 = 3.0;

// The most a surface is lit, as a part of its light in the open (pathtrace.wgsl's).
const MOST_RATIO: f32 = 1.2;

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn inside(p: vec2<i32>) -> bool {
    return p.x >= 0 && p.y >= 0 && p.x < i32(dn.width) && p.y < i32(dn.height);
}

// Where what pixel `p` shows is in eye space, `far` in front of the camera.
fn place(p: vec2<i32>, far: f32) -> vec3<f32> {
    let q = vec2<f32>(p);
    return vec3<f32>((q.x * dn.ray.x + dn.ray.y) * far, (q.y * dn.ray.z + dn.ray.w) * far, -far);
}

// How alike the surface of guide `a` (its normal and distance) at `at`, and that of guide `b` at
// pixel `q`, are: facing the same way, and the one on the other's plane.
fn alike(a: vec4<f32>, at: vec3<f32>, b: vec4<f32>, q: vec2<i32>) -> f32 {
    if (b.w <= 0.0) {
        return 0.0;
    }
    let f = max(dot(a.xyz, b.xyz), 0.0);
    let f4 = f * f * f * f;
    let f16 = f4 * f4 * f4 * f4;
    let off = abs(dot(a.xyz, place(q, b.w) - at));
    return f16 * f16 * exp(-off / (a.w * PLANE_PART + 1e-3));
}

// The temporal pass. In: 0 the game's lights' part as traced; 1, 2 the light from around and the
// specular light of the pixels traced; 3, 4 the guides of now and before; 5, 6 the light from
// around (its alpha: how many frames it holds) and specular before; 7 the lights' part before
// (its alpha likewise); 8 where each pixel's surface was (pathtrace.wgsl's `out_motion`); 9 the
// moments before. Out: 0, 1 the light from around and specular now (0's alpha: frames held);
// 2 the lights' part now (its alpha: frames held, below 0
// where it is the same all round: no shadow's edge is near); 3 the moments: the first two of the luminance of
// the light from around, then of the specular's.
@compute @workgroup_size(8, 8)
fn cs_temporal(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= dn.width || id.y >= dn.height) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let guide = textureLoad(in3, p, 0);
    if (guide.w <= 0.0) {
        textureStore(out0, p, vec4<f32>(0.0));
        textureStore(out1, p, vec4<f32>(0.0));
        textureStore(out2, p, vec4<f32>(0.0));
        textureStore(out3, p, vec4<f32>(0.0));
        return;
    }
    let at = place(p, guide.w);

    // This picture's light from around here: that of the pixels traced round it which show the
    // same surface, the nearer the more.
    let rate = i32(dn.rate);
    let phase = vec2<i32>(i32(dn.phase % dn.rate), i32(dn.phase / dn.rate));
    let traced = (vec2<i32>(i32(dn.width), i32(dn.height)) + rate - 1) / rate;
    let middle = vec2<i32>(floor((vec2<f32>(p - phase)) / f32(rate) + 0.5));
    var around = vec3<f32>(0.0);
    var specular = vec3<f32>(0.0);
    var weights = 0.0;
    var any_around = vec3<f32>(0.0);
    var any_weights = 0.0;
    // (And how it varies among them.)
    var sums = vec4<f32>(0.0);
    var count = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let t = middle + vec2<i32>(x, y);
            if (any(t < vec2<i32>(0)) || any(t >= traced)) {
                continue;
            }
            let q = t * rate + phase;
            let a = textureLoad(in1, t, 0);
            if (a.a <= 0.0) {
                continue;
            }
            let s = textureLoad(in2, t, 0).rgb;
            let d = vec2<f32>(q - p) / f32(rate);
            let near = exp(-dot(d, d) * 1.2);
            let same = alike(guide, at, textureLoad(in3, q, 0), q);
            any_around += a.rgb * near;
            any_weights += near;
            around += a.rgb * (near * same);
            specular += s * (near * same);
            weights += near * same;
            let la = luminance(a.rgb);
            let ls = luminance(s);
            sums += vec4<f32>(la, la * la, ls, ls * ls) * same;
            count += same;
        }
    }
    let found = weights > 1e-3;
    if (found) {
        around /= weights;
        specular /= weights;
        sums /= count;
    } else {
        // (Nothing like it was traced near it: a thing a pixel wide. What is round it will have to
        // do where there is no history either.)
        around = select(vec3<f32>(0.5), any_around / max(any_weights, 1e-4), any_weights > 0.0);
        specular = vec3<f32>(0.0);
        let l = luminance(around);
        sums = vec4<f32>(l, l * l + 0.04, 0.0, 0.0);
    }

    // The lights' part now, and the least and the most of it on the same surface round here.
    let direct = textureLoad(in0, p, 0).rgb;
    var least = direct;
    var most = direct;
    var alikes = 0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let q = p + vec2<i32>(x, y);
            if ((x == 0 && y == 0) || !inside(q) || alike(guide, at, textureLoad(in3, q, 0), q) < 0.2) {
                continue;
            }
            let c = textureLoad(in0, q, 0).rgb;
            least = min(least, c);
            most = max(most, c);
            alikes += 1;
        }
    }

    // The history: the four pixels around where the surface was, those that showed it; or, where
    // none did (a thin thing, and each picture is shifted by a part of a pixel), the most alike of
    // those next to them.
    var before_around = vec3<f32>(0.0);
    var before_specular = vec3<f32>(0.0);
    var before_direct = vec4<f32>(0.0);
    var before_moments = vec4<f32>(0.0);
    var frames = 0.0;
    var history = 0.0;
    let motion = textureLoad(in8, p, 0);
    if ((dn.flags & 1u) == 0u && motion.w > 0.0) {
        let was = vec2<f32>(p) + motion.xy;
        let corner = vec2<i32>(floor(was));
        let f = was - floor(was);
        // (As far from the camera as it was then, give or take the slant of the surface, and
        // facing much the same way: the camera turns a little between frames.)
        let slant = max(abs(dot(guide.xyz, normalize(at))), 0.08);
        let give = motion.z * (0.006 + 2.0 * abs(dn.ray.z) / slant) + 1e-3;
        for (var i = 0; i < 4; i++) {
            let q = corner + vec2<i32>(i & 1, i >> 1u);
            let w = select(1.0 - f.x, f.x, (i & 1) == 1) * select(1.0 - f.y, f.y, i >= 2);
            if (!inside(q) || w <= 0.001) {
                continue;
            }
            let before = textureLoad(in4, q, 0);
            if (before.w <= 0.0 || abs(before.w - motion.z) > give || dot(before.xyz, guide.xyz) < 0.75) {
                continue;
            }
            let a = textureLoad(in5, q, 0);
            before_around += a.rgb * w;
            frames += a.a * w;
            before_specular += textureLoad(in6, q, 0).rgb * w;
            let d = textureLoad(in7, q, 0);
            before_direct += vec4<f32>(d.rgb, abs(d.a)) * w;
            before_moments += textureLoad(in9, q, 0) * w;
            history += w;
        }
        if (history <= 0.01) {
            let middle = vec2<i32>(round(was));
            var best = give;
            var from_there = vec2<i32>(-1);
            for (var y = -1; y <= 1; y++) {
                for (var x = -1; x <= 1; x++) {
                    let q = middle + vec2<i32>(x, y);
                    if (!inside(q)) {
                        continue;
                    }
                    let before = textureLoad(in4, q, 0);
                    let off = abs(before.w - motion.z);
                    if (before.w > 0.0 && off < best && dot(before.xyz, guide.xyz) >= 0.75) {
                        best = off;
                        from_there = q;
                    }
                }
            }
            if (from_there.x >= 0) {
                let a = textureLoad(in5, from_there, 0);
                before_around = a.rgb;
                frames = a.a;
                before_specular = textureLoad(in6, from_there, 0).rgb;
                let d = textureLoad(in7, from_there, 0);
                before_direct = vec4<f32>(d.rgb, abs(d.a));
                before_moments = textureLoad(in9, from_there, 0);
                history = 1.0;
            }
        }
    }

    var held = 1.0;
    var held_direct = 1.0;
    var moments = sums;
    var light = around;
    var shine = specular;
    var lights = direct;
    if (history > 0.01) {
        let k = 1.0 / history;
        before_around *= k;
        before_specular *= k;
        before_direct *= k;
        before_moments *= k;
        frames *= k;
        // Where the light round here is further from what was gathered than its noise explains,
        // it has changed: the pictures before count for less.
        let noise = sqrt(max(sums.y - sums.x * sums.x, 0.0) / max(count, 1.0));
        let change = abs(sums.x - luminance(before_around)) - 2.5 * noise - 0.04;
        let keeps = select(MOST_HISTORY, mix(MOST_HISTORY, LEAST_HISTORY, clamp(change * 8.0, 0.0, 1.0)), found && change > 0.0);
        held = min(frames + 1.0, keeps);
        // (Nothing traced near it this picture: what was gathered stays as it is.)
        let part = select(0.0, 1.0 / held, found);
        light = mix(before_around, around, part);
        // What is mirrored, and the light of the game's glows, by a test of their own: gathered
        // over as few pictures where they have changed, whatever the light from around does.
        // (They went by its test alone. On a floor whose own light stays the same as something
        // walks over it, the reflection of what walked, or a lamp's patch of light, kept 47
        // parts in 48 of where it had been, and trailed behind for a second.)
        let noise_s = sqrt(max(sums.w - sums.z * sums.z, 0.0) / max(count, 1.0));
        let change_s = abs(sums.z - luminance(before_specular)) - 2.5 * noise_s - 0.04;
        let keeps_s = select(MOST_HISTORY, mix(MOST_HISTORY, LEAST_HISTORY, clamp(change_s * 8.0, 0.0, 1.0)), found && change_s > 0.0);
        shine = mix(before_specular, specular, select(0.0, 1.0 / min(held, keeps_s), found));
        moments = mix(before_moments, sums, select(0.0, max(1.0 / held, LEAST_MOMENTS_PART), found));
        // (What is kept of the lights' part is within what is round here now. Where hardly any of
        // the pixels round it are of the same surface, they do not say much.)
        let give = select(0.0, 0.15, alikes < 2);
        let kept = clamp(before_direct.rgb, least - give, most + give);
        held_direct = min(before_direct.a + 1.0, MOST_SHADOW_HISTORY);
        lights = mix(kept, direct, 1.0 / held_direct);
    }
    textureStore(out0, p, vec4<f32>(light, held));
    textureStore(out1, p, vec4<f32>(shine, 0.0));
    let edge = any(most - least > vec3<f32>(0.004));
    textureStore(out2, p, vec4<f32>(lights, select(-held_direct, held_direct, edge)));
    textureStore(out3, p, moments);
}

// One step of the filter of the light from around and the specular light. In: 0, 1 the two (from
// the second step on, alpha: their variance); 2 the guide; 3 the moments (the first step's: it
// works the variance out). Out: 0, 1 the same, filtered; after the first step 2 and 3 too: what the
// next frame's history starts from (better than unfiltered, SVGF finds), with the frames it holds.
@compute @workgroup_size(8, 8)
fn cs_filter(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= dn.width || id.y >= dn.height) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let centre_a = textureLoad(in0, p, 0);
    let centre_s = textureLoad(in1, p, 0);
    let guide = textureLoad(in2, p, 0);
    var out_a = centre_a;
    var out_s = centre_s;
    if (guide.w > 0.0) {
        var variance = vec2<f32>(centre_a.a, centre_s.a);
        if (dn.step == 0u) {
            let m = textureLoad(in3, p, 0);
            // (Little history: more than measured, to smooth it more.)
            variance = max(vec2<f32>(m.y - m.x * m.x, m.w - m.z * m.z), vec2<f32>(0.0)) * max(6.0 / max(centre_a.a, 1.0), 1.0);
        }
        let sigma = LIGHT_SIGMA * sqrt(variance) + 0.004;
        let at = place(p, guide.w);
        let la = luminance(centre_a.rgb);
        let ls = luminance(centre_s.rgb);
        let apart = 1 << dn.step;
        // (The middle one's share, then those beside it and those at the corners: a quarter, an
        // eighth and a sixteenth of it all.)
        var sum_a = centre_a.rgb * 0.25;
        var sum_s = centre_s.rgb * 0.25;
        var weights = vec2<f32>(0.25);
        var squares = vec2<f32>(0.0625);
        for (var i = 0; i < 9; i++) {
            let d = vec2<i32>(i % 3 - 1, i / 3 - 1);
            let q = p + d * apart;
            if (i == 4 || !inside(q)) {
                continue;
            }
            let same = alike(guide, at, textureLoad(in2, q, 0), q);
            if (same <= 0.001) {
                continue;
            }
            let k = select(0.0625, 0.125, d.x == 0 || d.y == 0) * same;
            let a = textureLoad(in0, q, 0).rgb;
            let s = textureLoad(in1, q, 0).rgb;
            let w = k * exp(-abs(vec2<f32>(luminance(a) - la, luminance(s) - ls)) / sigma);
            sum_a += a * w.x;
            sum_s += s * w.y;
            weights += w;
            squares += w * w;
        }
        let left = variance * squares / (weights * weights);
        out_a = vec4<f32>(sum_a / weights.x, left.x);
        out_s = vec4<f32>(sum_s / weights.y, left.y);
    }
    textureStore(out0, p, out_a);
    textureStore(out1, p, out_s);
    if (dn.step == 0u) {
        textureStore(out2, p, vec4<f32>(out_a.rgb, centre_a.a));
        textureStore(out3, p, vec4<f32>(out_s.rgb, 0.0));
    }
}

// The light put together for the raster pass. In: 0 the lights' part; 1, 2 the light from around
// and the specular; 3 the guide. Out: 0 the light a surface takes in, which its colour multiplies,
// and how far in front of the camera the surface it is for is (the raster pass takes the light of
// the same surface where a pixel's edge shows another: see `traced_light` in uber.wgsl); 1 the
// light added.
@compute @workgroup_size(8, 8)
fn cs_finish(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= dn.width || id.y >= dn.height) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let guide = textureLoad(in3, p, 0);
    if (guide.w <= 0.0) {
        textureStore(out0, p, vec4<f32>(0.0));
        textureStore(out1, p, vec4<f32>(0.0));
        return;
    }
    var direct = textureLoad(in0, p, 0).rgb;
    if ((dn.flags & 2u) == 0u) {
        // The last of the soft edges' noise: over the pixels two away each way that show the same
        // surface, where an edge is near (a few pixels in a hundred).
        var edge = false;
        for (var i = 0; i < 5; i++) {
            let q = p + vec2<i32>(select(0, i * 4 - 6, i == 1 || i == 2), select(0, i * 4 - 14, i == 3 || i == 4));
            edge = edge || (inside(q) && textureLoad(in0, q, 0).a > 0.0);
        }
        let at = place(p, guide.w);
        var sum = direct;
        var weights = 1.0;
        for (var i = 0; i < 25 && edge; i++) {
            let d = vec2<i32>(i % 5 - 2, i / 5 - 2);
            let q = p + d;
            if (i == 12 || !inside(q)) {
                continue;
            }
            let far = vec2<f32>(d);
            let w = exp(-dot(far, far) * 0.3) * alike(guide, at, textureLoad(in3, q, 0), q);
            sum += textureLoad(in0, q, 0).rgb * w;
            weights += w;
        }
        direct = sum / weights;
    }
    // What the surface is made of does to its light (pathtrace.wgsl's `out_shade` and
    // `out_highlight`: every pixel's, with no noise; multiplied in here, after all the
    // smoothing, a surface's relief is as sharp as its texture): the lights' part by its
    // relief, the light from around by its hollows, and its highlights, as much of them as the
    // lights that cast shadows reach it, which the lights' part says. (1, 0, 0, 0 and 0, 0, 0, 1
    // where nothing is told of it: the light as it is.)
    let shade = textureLoad(in4, p, 0);
    let highlight = textureLoad(in5, p, 0);
    let reached = clamp((luminance(direct) - shade.z) * shade.w, 0.0, 1.0);
    let lights = max(direct * shade.x + vec3<f32>(shade.y), vec3<f32>(0.0));
    // (Relief turned to the light is lit more than the surface in the open is, by a quarter at
    // most.)
    let most = max(MOST_RATIO * clamp(shade.x, 1.0, 1.25), shade.y);
    let light = min(lights + textureLoad(in1, p, 0).rgb * highlight.a, vec3<f32>(most));
    textureStore(out0, p, vec4<f32>(light, guide.w));
    textureStore(out1, p, vec4<f32>(textureLoad(in2, p, 0).rgb + highlight.rgb * reached, 0.0));
}
