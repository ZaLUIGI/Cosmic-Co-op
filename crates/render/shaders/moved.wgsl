// With an upscaler on, a picture between two upscaled ones: the last upscaled picture moved to
// where things are now, by the motion vectors this picture was drawn with.
//
// Pictures come several times as often as the screen shows them, and an upscaler takes as long
// for each as drawing the whole scene at the window's own size. So it is run as often as the
// screen needs, and the pictures in between are made here, which takes a fraction of the time
// (see `Upscale::plan` in `upscale.rs`).
//
// What was not in sight in the last picture is taken from this one: where something else was drawn
// there, nearer or further off, as that picture's depth says. (Told by its colour alone, the rim of
// what had moved away was left behind beside it, an outline of every post and wing.) What has
// changed since (light, particles) is brought back to the colours drawn here, where it is further
// from them than detail explains.

struct Moved {
    // The size of the window's picture, and of the one drawn (in the corner of its images).
    shown: vec2<f32>,
    drawn: vec2<f32>,
    // How far past the colours drawn round a pixel the last picture's may lie at the least.
    detail: f32,
    // How far the camera sees, from and to: what the depths are of.
    near: f32,
    far: f32,
    // Not 0: the picture drawn is in another light than the upscaled one (between two pictures of
    // traced light that DLSS Ray Reconstruction made, a surface is drawn in that light before it
    // is denoised: grainy, and paler or darker). Its colours then say nothing of what the colours
    // are to be, and the last picture is not held to them. (Held to them, the picture between
    // two of Ray Reconstruction's went pale and grainy wherever anything stirred: the steel band
    // round Bowser's lava tower behind every spark, in two pictures of three.)
    relit: f32,
}

var<immediate> moved: Moved;

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var motion: texture_2d<f32>;
@group(0) @binding(3) var last: texture_2d<f32>;
@group(0) @binding(4) var smp: sampler;
@group(0) @binding(5) var mask: texture_2d<f32>;
@group(0) @binding(6) var last_depth: texture_depth_2d;
// The last upscaled picture's colour as it was drawn (in the corner, as `picture`).
@group(0) @binding(7) var last_picture: texture_2d<f32>;
// And its mask.
@group(0) @binding(8) var last_mask: texture_2d<f32>;

// Over this, the mask says that a thing was not where its motion says, as it is new or has jumped,
// or is a particle, which moves on its own over what gives the motion there (`JUMPED_REACTIVE` in
// the uber shader): what the last picture has there is something else. (The interface's mask is
// under it: that stays where it is, and the last picture has it in full.)
const JUMPED: f32 = 0.925;
// And over this, it is a particle (`PARTICLE_REACTIVE`): where the last picture had one, what it has
// there moved on its own, not with what gives the motion there. (Moved with that, and held to the
// colours drawn here, a lava drop left a tinted ring where it had been.)
const PARTICLE: f32 = 0.975;
// And it is a large one, a drop of lava or a fireball and not a spark, where at least this many
// of nine places round a pixel are a particle's, each `moved.drawn.y / PARTICLE_REACH` pixels
// from the next: some 2% of the picture's height across or more.
const PARTICLE_LARGE: i32 = 5;
const PARTICLE_REACH: f32 = 120.0;

@vertex
fn vs_moved(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

// How far past the colours drawn round a pixel the last picture's may lie: the upscaler finds
// detail between the pixels drawn, which is no ghost. This much of how far apart they are, and
// `moved.detail` besides.
const DETAIL_SHARE: f32 = 0.25;

// And a point brighter (or darker) than all round it among the nine, as a star is: the upscaler
// made it as fine as it is, brighter than the one pixel drawn here shows it (drawn at half the
// size, a star is a part of a pixel), so it may lie past them by this many times as far as it
// stands out from the next brightest. (Held to them, a star was dimmed in every picture between
// two of the kit's and came back in the kit's own: in a sky full of stars, one in six of the
// window's 64-pixel squares flickered standing still.) Something larger that has moved on is
// not a point, and is held as before.
const POINT_SHARE: f32 = 3.0;

// Where what is drawn round a pixel is as it was drawn for the last upscaled picture, nothing there
// has changed, and the last picture is kept as it is: the colours drawn are held to only where they
// have changed since, by more than this much of how far apart they lie (and of `moved.detail`),
// fully at twice as much. (The nine are averaged: the last was drawn a part of a pixel aside, by its
// jitter, which moves a fine thing from one pixel to the next but not out of the nine.)
const CHANGED: f32 = 0.1;

// How much nearer or further off (a part of it) what the last picture shows may be and still be
// the same thing, besides how much the surface's own slant makes it. (At 4% and no more, a foot
// or a hand near the ground was taken for the ground, and left a faint second one on it.)
const SAME_DEPTH: f32 = 0.012;

// How far in front of the camera depth `d` is.
fn distance_of(d: f32) -> f32 {
    return moved.near * moved.far / max(moved.far - d * (moved.far - moved.near), 1e-6);
}

// The last picture at `at` (in its pixels), through a Catmull-Rom filter, which keeps it sharp
// where a plain average of four pixels would blur it: nine pixels' worth in five samples.
fn last_at(at: vec2<f32>) -> vec3<f32> {
    let middle = floor(at - 0.5) + 0.5;
    let f = at - middle;
    let texel = 1.0 / moved.shown;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let before = (middle - 1.0) * texel;
    let here = (middle + w2 / w12) * texel;
    let after = (middle + 2.0) * texel;
    let sides = vec4<f32>(w12.x * w0.y, w0.x * w12.y, w3.x * w12.y, w12.x * w3.y);
    let centre = w12.x * w12.y;
    var sum = textureSampleLevel(last, smp, here, 0.0).rgb * centre;
    sum += textureSampleLevel(last, smp, vec2<f32>(here.x, before.y), 0.0).rgb * sides.x;
    sum += textureSampleLevel(last, smp, vec2<f32>(before.x, here.y), 0.0).rgb * sides.y;
    sum += textureSampleLevel(last, smp, vec2<f32>(after.x, here.y), 0.0).rgb * sides.z;
    sum += textureSampleLevel(last, smp, vec2<f32>(here.x, after.y), 0.0).rgb * sides.w;
    return sum / (centre + sides.x + sides.y + sides.z + sides.w);
}

// How many times as large what is drawn at `mover` was in the last picture as it is here, from how
// its movement differs from one pixel to the next: a thing the camera has come nearer to since
// (or that has come nearer) was smaller then, each part of it moved the less the nearer the
// middle it lies. Each way the less of the two sides' differences, as at the edge of a thing one
// side is another thing's.
fn larger_then(mover: vec2<i32>, here: vec2<f32>, end: vec2<i32>) -> f32 {
    var grown = array<vec2<f32>, 2>(vec2<f32>(0.0), vec2<f32>(0.0));
    for (var i = 0; i < 2; i++) {
        let d = select(vec2<i32>(0, 1), vec2<i32>(1, 0), i == 0);
        let before = here - textureLoad(motion, clamp(mover - d, vec2<i32>(0), end), 0).xy;
        let after = textureLoad(motion, clamp(mover + d, vec2<i32>(0), end), 0).xy - here;
        grown[i] = select(after, before, dot(before, before) < dot(after, after));
    }
    let area = (1.0 + grown[0].x) * (1.0 + grown[1].y) - grown[1].x * grown[0].y;
    return clamp(sqrt(max(area, 0.01)), 0.7, 1.4);
}

@fragment
fn fs_moved(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    // The nine drawn pixels round it: their colours (at the edge of a thing, those of both sides:
    // held between those of one side, the smooth edge the upscaler gave it was cut back into steps),
    // and the movement of the nearest surface, so that the edge of a thing goes with the thing.
    let scale = moved.drawn / moved.shown;
    let end = vec2<i32>(moved.drawn) - 1;
    let middle = vec2<i32>(floor(at * scale));
    // (The colours are read below, where they are asked for.)
    var nearest = 2.0;
    var mover = middle;
    for (var i = 0; i < 9; i++) {
        let p = clamp(middle + vec2<i32>(i % 3 - 1, i / 3 - 1), vec2<i32>(0), end);
        let d = textureLoad(depth, p, 0);
        if (d < nearest) {
            nearest = d;
            mover = p;
        }
    }
    let came = textureLoad(motion, mover, 0).xy / scale;
    let was = at + came;
    // What the last picture shows there, the nearest of the nine too, and of eight a pixel further
    // out: what is just beside a thing there has some of its colour. And the nearest as wide here.
    let there = vec2<i32>(floor(was * scale));
    var nearest_then = 2.0;
    // (Whether a particle's solid part was at one of the nine there.)
    var particle_there = false;
    for (var i = 0; i < 18; i++) {
        let d = vec2<i32>(i % 3 - 1, (i % 9) / 3 - 1) * select(1, 2, i >= 9);
        nearest_then = min(nearest_then, textureLoad(last_depth, clamp(there + d, vec2<i32>(0), end), 0));
        if (i < 9) {
            particle_there = particle_there || textureLoad(last_mask, clamp(there + d, vec2<i32>(0), end), 0).x > PARTICLE;
        }
    }
    let now = distance_of(nearest);
    let then = distance_of(nearest_then);
    // It was another thing, where it was as far off as it is now, or as far as it was if it has
    // come nearer or gone further since, which its size then tells (`larger_then`), or between:
    // with the camera going fast by something near (round Bowser's lava tower on its lift), all it
    // passed was nearer or further by more than `SAME_DEPTH` in a picture's time and so taken for
    // another thing, and the picture between two upscaled ones was the one drawn nearly all over,
    // coarse and in the game's own light, in two pictures of three. (Where this one stands still,
    // what was there has to have moved off as well: beside the edge of a thing that stands still
    // too, all is as it was, and the last picture's smooth edge stays.) Most of a picture is one
    // thing, as it was, and what tells it is read only where it can be otherwise: the size cannot
    // take it further off than it was, whatever it is, and the slant only adds to how far it may
    // be; and the wide depth is read last.
    let near_most = SAME_DEPTH * min(now, then);
    var another = false;
    if (abs(now - then) > near_most) {
        let size_then = larger_then(mover, came * scale, end);
        let off = max(min(now, now / size_then) - then, then - max(now, now / size_then));
        if (off > near_most) {
            // (How much further the surface is a pixel on, each way the less of both sides.)
            var slant = 0.0;
            for (var i = 0; i < 2; i++) {
                let d = select(vec2<i32>(0, 1), vec2<i32>(1, 0), i == 0);
                let before = distance_of(textureLoad(depth, clamp(mover - d, vec2<i32>(0), end), 0));
                let after = distance_of(textureLoad(depth, clamp(mover + d, vec2<i32>(0), end), 0));
                slant += min(abs(before - now), abs(after - now));
            }
            let give = near_most + 3.0 * min(slant, 0.1 * now);
            if (off > give) {
                if (any(abs(came) > vec2<f32>(0.5))) {
                    another = true;
                } else {
                    // And the nearest as wide here.
                    var nearest_wide = nearest;
                    for (var i = 9; i < 18; i++) {
                        let d = vec2<i32>(i % 3 - 1, (i % 9) / 3 - 1) * 2;
                        nearest_wide = min(nearest_wide, textureLoad(depth, clamp(middle + d, vec2<i32>(0), end), 0));
                    }
                    let wide = distance_of(nearest_wide);
                    let off_wide = max(min(wide, wide / size_then) - then, then - max(wide, wide / size_then));
                    another = off_wide > SAME_DEPTH * min(wide, then) + 3.0 * min(slant, 0.1 * now);
                }
            }
        }
    }
    // From outside the picture, or a thing the last one does not have: there is only this one, as
    // it is drawn. (A particle over a thing that jumped has its mark, not the jump's: it goes as
    // particles do.)
    let jumped = textureLoad(mask, mover, 0).x;
    let uv = clamp(at * scale, vec2<f32>(0.5), moved.drawn - 0.5) / vec2<f32>(textureDimensions(picture));
    if (any(was < vec2<f32>(0.0)) || any(was > moved.shown) || another || (jumped > JUMPED && jumped <= PARTICLE)) {
        return vec4<f32>(textureSampleLevel(picture, smp, uv, 0.0).rgb, 1.0);
    }
    // A particle is here, or was there in the last picture, where it is a large one: a drop of
    // lava, a fireball (at least `PARTICLE_LARGE` of nine places, each `reach` pixels from the
    // next, are a particle's). A spark's bright middle is a few pixels with a faint glow round it
    // that stays with what it is over (`PARTICLE_SHOWS` in the uber shader), and so the spark
    // stays with it too, until the upscaler's next picture: taken out of the last picture, it left
    // a dark hole in the middle of its own glow, and put in from the picture drawn, a hard
    // square. (This one's is looked for here, not at `mover`: a particle writes no depth, and the
    // nearest of the nine is any of them.) Where there is one, there is only this picture, as it
    // is drawn. The places are counted only where a particle is: most of a picture has none.
    let reach = max(1, i32(round(moved.drawn.y / PARTICLE_REACH)));
    var particles = 0;
    if (particle_there) {
        for (var i = 0; i < 9; i++) {
            let d = vec2<i32>(i % 3 - 1, i / 3 - 1);
            particles += i32(textureLoad(last_mask, clamp(there + d * reach, vec2<i32>(0), end), 0).x > PARTICLE);
        }
    }
    if (particles >= PARTICLE_LARGE) {
        return vec4<f32>(textureSampleLevel(picture, smp, uv, 0.0).rgb, 1.0);
    }
    if (textureLoad(mask, middle, 0).x > PARTICLE) {
        particles = 0;
        for (var i = 0; i < 9; i++) {
            let d = vec2<i32>(i % 3 - 1, i / 3 - 1);
            particles += i32(textureLoad(mask, clamp(middle + d * reach, vec2<i32>(0), end), 0).x > PARTICLE);
        }
        if (particles >= PARTICLE_LARGE) {
            return vec4<f32>(textureSampleLevel(picture, smp, uv, 0.0).rgb, 1.0);
        }
    }
    var color: vec3<f32>;
    if (all(abs(came) < vec2<f32>(0.02))) {
        color = textureLoad(last, vec2<i32>(at), 0).rgb;
    } else {
        color = last_at(was);
    }
    if (moved.relit != 0.0) {
        // (Drawn in another light, and grainy with it, the colours drawn say nothing of what
        // these are to be: the last picture is not held to them. What has changed since stays as
        // it was until the upscaler's next picture, the game's next frame.)
        return vec4<f32>(color, 1.0);
    }
    var low = vec3<f32>(1e9);
    var high = vec3<f32>(-1e9);
    // (The next brightest and the next darkest.)
    var low2 = vec3<f32>(1e9);
    var high2 = vec3<f32>(-1e9);
    var sum = vec3<f32>(0.0);
    for (var i = 0; i < 9; i++) {
        let c = textureLoad(picture, clamp(middle + vec2<i32>(i % 3 - 1, i / 3 - 1), vec2<i32>(0), end), 0).rgb;
        sum += c;
        low2 = min(low2, max(low, c));
        high2 = max(high2, min(high, c));
        low = min(low, c);
        high = max(high, c);
    }
    let room = (high - low) * DETAIL_SHARE + moved.detail;
    let below = low - room - (low2 - low) * POINT_SHARE;
    let above = high + room + (high - high2) * POINT_SHARE;
    // Held to the colours drawn only where it lies beyond them: where it does not, holding it
    // changes nothing, and what has changed round it is not looked at.
    let held_to = clamp(color, below, above);
    if (all(held_to == color)) {
        return vec4<f32>(color, 1.0);
    }
    // How much has changed round it since the last was drawn.
    var sum_then = vec3<f32>(0.0);
    for (var i = 0; i < 9; i++) {
        sum_then += textureLoad(last_picture, clamp(there + vec2<i32>(i % 3 - 1, i / 3 - 1), vec2<i32>(0), end), 0).rgb;
    }
    let change = abs(sum - sum_then) / 9.0;
    let changed = (high - low) * CHANGED + moved.detail * 0.5;
    let held = smoothstep(changed, 2.0 * changed, change);
    return vec4<f32>(mix(color, held_to, held), 1.0);
}
