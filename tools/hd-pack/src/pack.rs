//! Building the pack: every distinct texture upscaled, given a full mip chain, compressed to BC7
//! and written as one DDS file named by its key. The build is resumable: files already written
//! for the same model are kept, and the manifest is written only once every texture is done.

use crate::fidelity;
use crate::models::Set;
use crate::scan::Found;
use crate::upscale::{self, Rgba, Upscaler};
use sb4_assets::textures::GameTexture;
use sb4_hd::dds::{self, Format, Texture};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Records the models, layout and recipe a pack folder is being built with.
const STAMP: &str = sb4_hd::BUILD_NOTE;

/// Lists how each copy in a pack folder came to be made (see [`Made`]).
pub const MADE: &str = sb4_hd::manage::MADE_NOTE;

/// How copies are made, beyond the models and the fidelity thresholds the stamp names: raised
/// when that changes, so a pack built the old way starts over. (The layout the game reads is
/// `sb4_hd::PACK_VERSION`.)
/// 2: transparency and font glyph sheets through their own network; drawn art's colour through
/// the faithful one; a refused copy gives way to the other colour network's.
/// 3: a see-through CMPR texel that has a colour keeps it (see [`upscale::filler`]); before,
/// every one was painted black, which showed as dark lines where such a texture repeats on a
/// surface that ignores alpha. Only those textures' copies differ from recipe 2's.
/// 4: every copy's chain goes on below the original's smallest level, down to one texel (see
/// [`hd_levels`]); the levels a recipe 3 copy has are unchanged. A pack built by recipe 2 or 3
/// is brought up to date without starting over (see [`carry_over`]).
/// 5: the copies a review found wrong are left out (see [`crate::reviewed`]); every other copy
/// is as recipe 4 made it.
/// 6: the review's list says of each texture whether it is left out or its copy is made by the
/// other colour network; copies of textures the list does not name are as before.
/// 7: every texture with a picture in it gets a copy. Copies are made from the texture with its
/// dither and rounding taken out, start from its smooth enlargement, take strong lines from the
/// faithful network and finer detail only where every network agrees, and are held to what the
/// original supports (see [`crate::clean`] and [`Upscaler::make`]); a copy the check would
/// have refused is made gentler or smooth instead, and the review's list says which textures
/// are made that way from the start. Every copy differs from recipe 6's: an older pack starts over.
/// 8: a texture with painted mip levels gets a second copy as well, of each of its levels, for
/// each way it is stored with them (see [`hd_levels`] and `sb4_hd::painted_key`); every other
/// copy is as recipe 7 made it, and a recipe 7 pack is brought up to date in place, its painted
/// copies (and any texture new to the scan) made and nothing else (see [`carries_over`]).
pub const RECIPE: u32 = 8;

/// Whether a pack stamped `built` is brought up to date in place by a build stamped `stamp`: it
/// was built by recipe 7 the way this build builds (models, layout, fidelity), which made every
/// copy as recipe 8 does but the painted ones.
fn carries_over(built: &str, stamp: &str) -> bool {
    let without_painted: String = stamp.lines().filter(|line| *line != sb4_hd::PAINTED_NOTE).map(|line| format!("{line}\n")).collect();
    built == without_painted.replacen(&format!("recipe = {RECIPE}\n"), "recipe = 7\n", 1)
}

/// A copy no texel of which differs from the original drawn larger by more than this (0-255)
/// shows nothing the original does not, and is left out: flat fills, even gradients.
pub const SAME_PICTURE: u8 = 2;

/// A mip level differing from the box-filtered largest level by more than this (mean absolute
/// difference per channel, 0-255) was drawn by hand, and is kept as it is.
const ARBITRARY_MIP: f32 = 6.0;

/// A texture of one colour gains nothing; the game keeps the original.
pub fn worth_upscaling(_t: &GameTexture, level0: &Rgba) -> bool {
    let first = &level0.pixels[..4];
    level0.pixels.chunks_exact(4).any(|p| p != first)
}

/// Half the size, averaging 2x2 texels with colour weighted by alpha.
pub fn down2(img: &Rgba) -> Rgba {
    let (w, h) = ((img.width / 2).max(1), (img.height / 2).max(1));
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut weighted = [0u32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let sx = (x * 2 + dx).min(img.width - 1);
                let sy = (y * 2 + dy).min(img.height - 1);
                let p = &img.pixels[((sy * img.width + sx) * 4) as usize..][..4];
                for c in 0..4 {
                    sum[c] += p[c] as u32;
                }
                for c in 0..3 {
                    weighted[c] += p[c] as u32 * p[3] as u32;
                }
            }
            for c in 0..3 {
                let v = if sum[3] > 0 { (weighted[c] + sum[3] / 2) / sum[3] } else { (sum[c] + 2) / 4 };
                pixels.push(v as u8);
            }
            pixels.push(((sum[3] + 2) / 4) as u8);
        }
    }
    Rgba { width: w, height: h, pixels }
}

/// Half the size, each channel the plain mean of 2x2 texels: for textures whose alpha is
/// brightness rather than cover (the intensity formats), where weighting colour by it would keep
/// a faint star or glow at full brightness however small it is drawn.
pub fn down2_plain(img: &Rgba) -> Rgba {
    let (w, h) = ((img.width / 2).max(1), (img.height / 2).max(1));
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let sx = (x * 2 + dx).min(img.width - 1);
                let sy = (y * 2 + dy).min(img.height - 1);
                let p = &img.pixels[((sy * img.width + sx) * 4) as usize..][..4];
                for c in 0..4 {
                    sum[c] += p[c] as u32;
                }
            }
            pixels.extend(sum.map(|v| ((v + 2) / 4) as u8));
        }
    }
    Rgba { width: w, height: h, pixels }
}

/// The levels below `last`, each half the one before, down to one texel.
fn small_levels(last: &Rgba, intensity: bool) -> Vec<Rgba> {
    let mut levels: Vec<Rgba> = Vec::new();
    loop {
        let from = levels.last().unwrap_or(last);
        if from.width <= 1 && from.height <= 1 {
            return levels;
        }
        levels.push(if intensity { down2_plain(from) } else { down2(from) });
    }
}

/// How a texture's copy came to be made (see [`top_level`]), from the most the networks may
/// add to the least.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Made {
    /// By the networks.
    Network,
    /// By the networks, held closer to the smooth enlargement: the review's list says so, or
    /// the networks' own copy strayed too far from the original.
    Gentle,
    /// The smooth enlargement: the list says so, the texture is noise from texel to texel
    /// (where a network can only invent something else), or the gentle copy strayed too.
    Smooth,
    /// No copy: it would show nothing the original drawn larger does not.
    Same,
}

impl Made {
    fn parse(word: &str) -> Option<Made> {
        [Made::Network, Made::Gentle, Made::Smooth, Made::Same].into_iter().find(|m| format!("{m:?}") == word)
    }

    /// The way to make a copy that comes out like this one.
    fn how(self) -> upscale::Make {
        match self {
            Made::Network => upscale::Make::Network,
            Made::Gentle => upscale::Make::Gentle,
            Made::Smooth | Made::Same => upscale::Make::Smooth,
        }
    }
}

/// The textures that belong together and are made the same way: the frames of one animation,
/// the sheets of one font, the faces of one eye. They are the ones of one file, format and size
/// whose names differ only in the number they end with. A frame the networks may sharpen
/// beside one held smooth would flicker as the animation runs.
pub fn group_of(t: &GameTexture) -> (String, String, u32, u32, u32) {
    // `Name12`, `Name.3`, `Sheet.brfnt#7`, and `steam03_ia` (the particles' names end with what
    // their texels hold): the name without its last run of digits.
    let (stem, kind) = match t.name.rfind('_') {
        Some(at) if (1..=3).contains(&(t.name.len() - at - 1)) && t.name[at + 1..].chars().all(|c| c.is_ascii_lowercase()) => t.name.split_at(at),
        _ => (t.name.as_str(), ""),
    };
    let name = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let name = if name.len() == stem.len() { name } else { name.trim_end_matches(['.', '#', '_']) };
    (t.source.clone(), format!("{name}{kind}"), t.format, t.width, t.height)
}

/// How the list (`reviewed.txt`) has a texture's copy made: its own word or, for one of a
/// group, the gentlest word on any of the group (see [`group_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// The list names neither it nor its group: by the networks.
    Network,
    Gentle,
    Smooth,
    /// No copy: the game reads it as numbers.
    Leave,
}

impl Asked {
    fn parse(word: &str) -> Option<Asked> {
        [Asked::Network, Asked::Gentle, Asked::Smooth, Asked::Leave].into_iter().find(|a| format!("{a:?}") == word)
    }

    /// The way to start making the copy; none for a texture left as it is.
    fn how(self) -> Option<upscale::Make> {
        match self {
            Asked::Network => Some(upscale::Make::Network),
            Asked::Gentle => Some(upscale::Make::Gentle),
            Asked::Smooth => Some(upscale::Make::Smooth),
            Asked::Leave => None,
        }
    }
}

/// What the list asks for each of `found`, by key. `listed` is the list's word on a key
/// ([`crate::reviewed::action`]).
pub fn asked(found: &[Found], listed: &dyn Fn(u64) -> Option<crate::reviewed::Action>) -> std::collections::HashMap<u64, Asked> {
    use crate::reviewed::Action;
    // The gentlest word on any texture of each group.
    let mut groups: std::collections::HashMap<_, Asked> = std::collections::HashMap::new();
    for f in found {
        let word = match listed(f.key) {
            Some(Action::Smooth) => Asked::Smooth,
            Some(Action::Gentle) => Asked::Gentle,
            _ => continue,
        };
        let entry = groups.entry(group_of(&f.texture)).or_insert(word);
        if word == Asked::Smooth {
            *entry = word;
        }
    }
    found
        .iter()
        .map(|f| {
            let word = match listed(f.key) {
                Some(Action::Leave) => Asked::Leave,
                _ => groups.get(&group_of(&f.texture)).copied().unwrap_or(Asked::Network),
            };
            (f.key, word)
        })
        .collect()
}

/// What a pack folder's `made.txt` says of each texture it has dealt with: how its copy came
/// out and what the list asked for it then (not in lines written before that was recorded).
/// The last word on a texture counts.
pub fn read_made(pack: &Path) -> std::collections::HashMap<u64, (Made, Option<Asked>)> {
    std::fs::read_to_string(pack.join(MADE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let key = u64::from_str_radix(words.next()?, 16).ok()?;
            Some((key, (Made::parse(words.next()?)?, words.next().and_then(Asked::parse))))
        })
        .collect()
}

/// The textures of `found` that the pack has dealt with another way than the list asks now
/// (`asked`, see [`asked`]): their entry in `reviewed.txt` was added, changed or removed since.
/// A copy from before the list's word was recorded counts when it cannot have come from that
/// word: asked smooth and not smooth, asked gentle and drawn by the networks unheld, or asked
/// to be left and there. (A gentle or smooth one the list does not name may have come out so
/// by itself, and stays.)
pub fn changed(found: &[Found], pack: &Path, asked: &std::collections::HashMap<u64, Asked>) -> Vec<u64> {
    let made = read_made(pack);
    found
        .iter()
        .filter(|f| {
            let (Some(&(made, recorded)), Some(&now)) = (made.get(&f.key), asked.get(&f.key)) else { return false };
            let copy = file_for(pack, f.key).is_file();
            match recorded {
                Some(then) => then != now && (copy || left_out_marker(pack, f.key).is_file()),
                None => copy && matches!((now, made), (Asked::Smooth, Made::Network | Made::Gentle) | (Asked::Gentle, Made::Network) | (Asked::Leave, _)),
            }
        })
        .map(|f| f.key)
        .collect()
}

/// Takes out of the pack what it holds for the textures [`changed`] names, so the build makes
/// them again the way the list asks now. How many there were.
fn forget_changed(found: &[Found], pack: &Path, asked: &std::collections::HashMap<u64, Asked>) -> Result<usize, String> {
    let keys = changed(found, pack, asked);
    for f in found.iter().filter(|f| keys.contains(&f.key)) {
        let painted = f.painted_keys().into_iter().map(|key| file_for(pack, key));
        for path in [file_for(pack, f.key), left_out_marker(pack, f.key)].into_iter().chain(painted) {
            if path.is_file() {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }
    Ok(keys.len())
}

/// Whether `copy` shows nothing that `original` drawn larger does not (see [`SAME_PICTURE`]).
pub fn same_picture(original: &Rgba, copy: &Rgba, wrap: (sb4_assets::textures::Wrap, sb4_assets::textures::Wrap)) -> bool {
    let plain = upscale::bilinear(original, sb4_hd::SCALE, wrap);
    plain.pixels.len() == copy.pixels.len() && plain.pixels.iter().zip(&copy.pixels).all(|(a, b)| a.abs_diff(*b) <= SAME_PICTURE)
}

/// The largest level of a texture's copy and how it was made, starting the way `how` says:
/// the networks' copy unless it strays from the original as a redrawn one does (see
/// [`fidelity::Measure::refusal`]), then a gentle one, then the smooth enlargement, which
/// cannot stray. A texture that is noise from texel to texel goes straight to the smooth one.
/// The networks' copies are made true to the texture with its dither and rounding taken out.
pub fn top_level(level0: &Rgba, kind: upscale::Kind, wrap: (sb4_assets::textures::Wrap, sb4_assets::textures::Wrap), up: &Upscaler, how: upscale::Make) -> (Rgba, Made) {
    use upscale::Make;
    let cleaned = up.cleaned(level0, kind, wrap);
    let noise = {
        let (detail, spread) = (fidelity::fine_detail(level0), fidelity::spread(level0));
        detail >= fidelity::NOISE_DETAIL && spread > 0.0 && detail / spread >= fidelity::NOISE_SHARE
    };
    let steps: &[(Make, Made)] = match how {
        _ if noise => &[],
        Make::Network => &[(Make::Network, Made::Network), (Make::Gentle, Made::Gentle)],
        Make::Gentle => &[(Make::Gentle, Made::Gentle)],
        Make::Smooth => &[],
    };
    let mut drawn = upscale::Drawn::default();
    for &(make, made) in steps {
        if let Ok(top) = fidelity::true_to(&cleaned, up.make_with(level0, kind, wrap, make, &mut drawn), kind, wrap) {
            return (top, made);
        }
    }
    // The smooth enlargement is the cleaned texture drawn larger and nothing else: it has its
    // colours and brightness already, and putting back what its texels lack of the original's
    // sharpness would only lay a faint grid of ripples over it.
    (up.make(level0, kind, wrap, Make::Smooth), Made::Smooth)
}

/// Whether `f` has painted levels the pack has no copy of yet (a pack built before those copies
/// were made, by recipe 7, or with `SB4_PAINTED_HD=0`). Asked of a texture whose usual copy is
/// there.
fn painted_missing(f: &Found, pack: &Path) -> bool {
    painted_copies() && f.stored().any(|t| t.levels > 1 && painted_levels(t) && !file_for(pack, sb4_hd::painted_key(f.key, &t.data)).is_file())
}

/// Whether the texture's mip levels are painted, as the game finds out.
pub fn painted_levels(t: &GameTexture) -> bool {
    let mut rgba = Vec::new();
    for level in 0..t.levels.max(1) {
        rgba.extend_from_slice(&upscale::decode_level(t, level).pixels);
    }
    sb4_gx::texture::PaintedMips::of(&rgba, t.width, t.height, t.levels.max(1)).any()
}

/// The HD mip chain and how its largest level was made, or None with [`Made::Same`] when the
/// copy would show nothing new and the game keeps the original. Level 0 is the upscaled
/// largest level (see [`top_level`]) and level 1 halves it. From the original's size down the
/// levels are the original's own, so
/// surfaces drawn no larger than the console drew them look as they did: each halves the one
/// before, except where the game's level was drawn by hand, which is kept.
/// The chain has two levels more than the original at the top, and below the original's
/// smallest level it goes on down to one texel: the game samples no further than its own
/// levels, but the VR theater's room draws its scenery far smaller than the console ever did,
/// and without smaller levels a sky's stars sparkle as the head moves.
///
/// A texture whose levels are painted gets a second chain as well: a copy of each level, one for
/// each way it is stored with painted levels (`f.stored()`; `f.texture` is `t`).
pub fn hd_levels(f: &Found, level0: Rgba, up: &Upscaler, how: upscale::Make) -> (Option<Chains>, Made) {
    let (t, uses) = (&f.texture, &f.uses[..]);
    let wrap = (t.wrap_s, t.wrap_t);
    let kind = upscale::kind_of(t, uses, &level0);
    let (top, made) = top_level(&level0, kind, wrap, up, how);
    if same_picture(&level0, &top, wrap) {
        return (None, Made::Same);
    }
    // Each level of a texture with painted levels shows something of its own, and the game
    // picks among them as the console does: for that, a second chain with a copy of each,
    // made the way the largest came out (see `sb4_hd::painted_key`).
    let painted = if painted_copies() {
        // Every way it is stored shares the largest level, and so its copy.
        f.stored()
            .filter(|stored| painted_levels(stored))
            .map(|stored| {
                let mut levels = vec![top.clone()];
                for j in 1..stored.levels {
                    levels.push(top_level(&upscale::decode_level(stored, j), kind, wrap, up, made.how()).0);
                }
                (sb4_hd::painted_key(f.key, &stored.data), levels)
            })
            .collect()
    } else {
        Vec::new()
    };
    // (An intensity texture's levels each the plain mean of the one above: see `down2_plain`. Its
    // copies made by recipe 8 before this was so keep a little more of their brightness further
    // down, and are not made again for it.)
    let half: fn(&Rgba) -> Rgba = if kind.intensity { down2_plain } else { down2 };
    let mut levels = vec![top];
    levels.push(half(&levels[0]));
    // Keep the decoded base in the chain. Only the smaller reference
    // levels need separate storage, even for textures with painted mips.
    if t.levels > 0 {
        levels.push(level0);
    }
    let mut reference = None;
    for j in 1..t.levels {
        let filtered = half(reference.as_ref().unwrap_or(&levels[2]));
        let own = upscale::decode_level(t, j);
        let next = if fidelity::mean_difference(&filtered, &own) > ARBITRARY_MIP {
            own
        } else {
            half(levels.last().unwrap())
        };
        reference = Some(filtered);
        levels.push(next);
    }
    let small = small_levels(levels.last().unwrap(), kind.intensity);
    levels.extend(small);
    (Some(Chains { usual: levels, painted }), made)
}

/// The mip chains of a texture's copies (see [`hd_levels`]).
pub struct Chains {
    /// Two levels more than the game's at the top, the game's own from there, down to one texel.
    pub usual: Vec<Rgba>,
    /// For a texture with painted levels: a copy of each of the game's levels, under its key
    /// (`sb4_hd::painted_key`), for each way it is stored with painted levels.
    pub painted: Vec<(u64, Vec<Rgba>)>,
}

/// One level as BC7 blocks; partial blocks repeat the last row and column.
fn bc7(img: &Rgba) -> Vec<u8> {
    let (pw, ph) = (img.width.div_ceil(4) * 4, img.height.div_ceil(4) * 4);
    let padded;
    let data = if (pw, ph) == (img.width, img.height) {
        &img.pixels
    } else {
        let mut p = Vec::with_capacity((pw * ph * 4) as usize);
        for y in 0..ph {
            let sy = y.min(img.height - 1);
            for x in 0..pw {
                let sx = x.min(img.width - 1);
                p.extend_from_slice(&img.pixels[((sy * img.width + sx) * 4) as usize..][..4]);
            }
        }
        padded = p;
        &padded
    };
    let surface = intel_tex_2::RgbaSurface { data, width: pw, height: ph, stride: pw * 4 };
    let opaque = img.pixels.chunks_exact(4).all(|p| p[3] == 255);
    let settings = if opaque { intel_tex_2::bc7::opaque_slow_settings() } else { intel_tex_2::bc7::alpha_slow_settings() };
    intel_tex_2::bc7::compress_blocks(&settings, &surface)
}

pub fn encode(levels: &[Rgba]) -> Texture {
    Texture { format: Format::Bc7, width: levels[0].width, height: levels[0].height, levels: levels.iter().map(bc7).collect() }
}

pub fn file_for(pack: &Path, key: u64) -> PathBuf {
    pack.join(sb4_hd::file_name(key))
}

/// An empty file recording that the texture's copy was refused and left out, so a resumed or
/// repeated build does not upscale it again.
pub fn left_out_marker(pack: &Path, key: u64) -> PathBuf {
    pack.join(format!("{key:016x}.original"))
}

/// The textures of `found` that a build into `pack` makes a copy for (or a note that it is left
/// as it is): those with neither, of which `needs_file` is true (a texture of one colour is
/// left without either, and is not counted). How many, and how many texels they have.
pub fn lacking(found: &[Found], pack: &Path, needs_file: &dyn Fn(&Found) -> bool) -> (usize, u64) {
    let mut count = 0;
    let mut texels = 0u64;
    for f in found.iter().filter(|f| !done(pack, f.key) && needs_file(f)) {
        count += 1;
        texels += f.texture.width as u64 * f.texture.height as u64;
    }
    (count, texels)
}

/// Whether an earlier build for this model and layout already dealt with the texture.
pub fn done(pack: &Path, key: u64) -> bool {
    file_for(pack, key).is_file() || left_out_marker(pack, key).is_file()
}

/// Takes the lock for building the pack at `pack`, so that two builds do not write over each
/// other's files. It is a file beside the pack folder (`pack.lock`), not in it: a folder with a
/// file open in it cannot be renamed, and the finished pack is renamed into place (see [`place`]).
/// The file stays there; a lock lasts as long as the program that holds it, so a build that is
/// killed leaves none behind. Fails at once, saying so, when another build holds it. The lock
/// goes when the file is dropped.
pub fn lock(pack: &Path) -> Result<std::fs::File, String> {
    let path = sb4_hd::sibling(pack, "lock");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let file = std::fs::OpenOptions::new().create(true).write(true).truncate(false).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(format!("another build of the HD texture pack is at work in {}; wait until it is done, or stop it, and try again", pack.display()))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// Where the pack is to be built. A finished pack is left as it is while a pack built another
/// way (other recipe, layout, models or fidelity) is made beside it, in `<pack>.next`; one built
/// the same way is added to in place. With no finished pack the build is in `pack`.
pub fn place(pack: &Path, stamp: &str) -> PathBuf {
    let built = std::fs::read_to_string(pack.join(STAMP)).unwrap_or_default();
    if sb4_hd::is_complete(pack) && built != stamp && !carries_over(&built, stamp) { sb4_hd::sibling(pack, "next") } else { pack.to_path_buf() }
}

/// Puts a finished `<pack>.next` in the place of `pack`, and finishes or repairs what a build
/// that was killed in the middle of that left (see `sb4_hd::manage::settle`, which the launcher
/// uses too).
pub use sb4_hd::manage::settle;

fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("dds.tmp");
    // On a full disk, say: what was written of it would only take up more of it.
    // And on the drive before it has its name: a build gone on with after a power cut takes a copy that
    // is there for made, and would keep an empty one for good.
    let write = || {
        let mut file = std::fs::File::create(&tmp)?;
        std::io::Write::write_all(&mut file, bytes)?;
        file.sync_all()
    };
    write().and_then(|()| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Clears a pack folder that was built with another model, layout or fidelity pass, and stamps it
/// with this one. (One that [`carries_over`] keeps what it has.)
fn prepare(pack: &Path, stamp: &str) -> Result<(), String> {
    std::fs::create_dir_all(pack).map_err(|e| format!("{}: {e}", pack.display()))?;
    let stamp_path = pack.join(STAMP);
    let current = std::fs::read_to_string(&stamp_path).unwrap_or_default();
    if current != stamp && carries_over(&current, stamp) {
        // (Stamped at once: a build broken off finds the painted copies still missing, and
        // makes them.)
        eprintln!("[hd-pack] a recipe 7 pack: its copies stay, and what recipe {RECIPE} adds to them is made");
        std::fs::write(&stamp_path, stamp).map_err(|e| e.to_string())?;
    } else if current != stamp {
        let mut removed = 0;
        for entry in std::fs::read_dir(pack).map_err(|e| e.to_string())?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            // (What the player keeps in the folder stays. The note of the build under way is its own.)
            if entry.file_type().is_ok_and(|kind| kind.is_file()) && sb4_hd::manage::is_builders(&name) && name != sb4_hd::manage::ADDING_NOTE && name != STAMP {
                std::fs::remove_file(entry.path()).map_err(|e| format!("{name}: {e}"))?;
                removed += 1;
            }
        }
        if removed > 0 {
            eprintln!("[hd-pack] the pack was built with another model or layout; removed {removed} files");
        }
        std::fs::write(&stamp_path, stamp).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// How many textures are made at once (see [`build`]): enough that the graphics card has one's
/// work queued while another's is on the processor.
const MAKERS: usize = 2;

/// The most texels (of the original textures) in the making at once, so that large textures do
/// not fill the memory when several are under way: a texture's copies, the networks' drawings
/// of it and its checks take about a kilobyte for each of its texels. One texture is always let
/// through, however large.
const TEXELS_AT_ONCE: u64 = 1_500_000;

/// A count of texels in the making that waits when there are too many (see [`TEXELS_AT_ONCE`]).
struct Room {
    left: Mutex<u64>,
    freed: Condvar,
    most: u64,
}

struct Held<'a> {
    room: &'a Room,
    texels: u64,
}

impl Room {
    fn new(most: u64) -> Room {
        Room { left: Mutex::new(most), freed: Condvar::new(), most }
    }

    /// Waits for room for `texels` and holds it until the result is dropped.
    fn take(&self, texels: u64) -> Held<'_> {
        let texels = texels.min(self.most);
        let mut left = self.left.lock().unwrap();
        while *left < texels {
            left = self.freed.wait(left).unwrap();
        }
        *left -= texels;
        Held { room: self, texels }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        *self.room.left.lock().unwrap() += self.texels;
        self.room.freed.notify_all();
    }
}

/// What the textures made so far add up to, and where the build writes how they were made.
struct Progress {
    summary: Summary,
    made_log: std::fs::File,
    texels_done: u64,
    /// Textures finished in this run.
    textures_done: usize,
    last_report: Instant,
}

/// Makes the copy of one texture of the build's list and hands it to the compression threads.
fn make_one(
    f: &Found,
    up: &Upscaler,
    asked: &std::collections::HashMap<u64, Asked>,
    made_before: &std::collections::HashMap<u64, Made>,
    painted_only: &std::collections::HashSet<u64>,
    pack: &Path,
    sender: &mpsc::SyncSender<Job>,
    progress: &Mutex<Progress>,
) -> Result<(), String> {
    let t = &f.texture;
    let level0 = upscale::decode_level(t, 0);
    let word = asked[&f.key];
    let record = |made: Made| {
        use std::io::Write;
        let path = pack.join(MADE);
        writeln!(progress.lock().unwrap().made_log, "{:016x} {made:?} {word:?}", f.key).map_err(|e| format!("{}: {e}", path.display()))
    };
    if !worth_upscaling(t, &level0) {
        progress.lock().unwrap().summary.skipped += 1;
        return Ok(());
    }
    // (None: the game reads its texels as numbers, and it keeps the original.)
    // A copy made before keeps the way it was made, which its painted copies follow.
    let how = match made_before.get(&f.key) {
        Some(&made) if painted_only.contains(&f.key) && made != Made::Same => Some(made.how()),
        _ => word.how(),
    };
    let stopped = "the compression threads stopped";
    match how.map(|how| hd_levels(f, level0, up, how)) {
        Some((Some(chains), _)) if painted_only.contains(&f.key) => {
            progress.lock().unwrap().summary.painted += chains.painted.len();
            sender.send(Job { key: f.key, levels: None, painted: chains.painted }).map_err(|_| stopped)?;
        }
        // Its copy stays as it was made.
        _ if painted_only.contains(&f.key) => {}
        Some((Some(chains), made)) => {
            {
                let summary = &mut progress.lock().unwrap().summary;
                summary.painted += chains.painted.len();
                summary.written += 1;
                summary.gentle += usize::from(made == Made::Gentle);
                summary.smooth += usize::from(made == Made::Smooth);
            }
            sender.send(Job { key: f.key, levels: Some(chains.usual), painted: chains.painted }).map_err(|_| stopped)?;
            record(made)?;
        }
        _ => {
            let marker = left_out_marker(pack, f.key);
            std::fs::write(&marker, b"").map_err(|e| format!("{}: {e}", marker.display()))?;
            progress.lock().unwrap().summary.left += 1;
            record(Made::Same)?;
        }
    }
    Ok(())
}

struct Job {
    key: u64,
    /// The usual copy; none when only the painted ones are made (see [`painted_missing`]).
    levels: Option<Vec<Rgba>>,
    /// The copies for painted mip levels, when they are made: written first, each under its own
    /// key (see `sb4_hd::painted_key`), so the usual copy, which marks the texture done, is never
    /// there without them.
    painted: Vec<(u64, Vec<Rgba>)>,
}

#[derive(Default)]
pub struct Summary {
    /// Copies made now, of which `gentle` and `smooth` came out that way (see [`Made`]).
    pub written: usize,
    pub gentle: usize,
    pub smooth: usize,
    /// Copies made again, gentler, to be like the others of their group (see [`group_of`]).
    pub alike: usize,
    /// Textures made again because the list asks for them another way than when the pack
    /// made them (counted in the others too).
    pub changed: usize,
    /// Copies kept from an earlier run of this build.
    pub kept: usize,
    /// Copies made for painted mip levels (counted apart from the others).
    pub painted: usize,
    /// Textures of one colour: nothing to copy.
    pub skipped: usize,
    /// Textures left as they are: their copy would show nothing new, or the game reads their
    /// texels as numbers and the review's list says to leave them.
    pub left: usize,
}

fn minutes(seconds: f64) -> String {
    if seconds < 90.0 { format!("{seconds:.0} s") } else { format!("{:.0} min", seconds / 60.0) }
}

/// What `build.txt` holds for a pack built with this layout, model and fidelity pass; a pack
/// folder holding anything else starts over.
pub fn stamp(models: &Set) -> String {
    let mut text = format!("version = {}\nrecipe = {RECIPE}\n", sb4_hd::PACK_VERSION);
    for (role, m) in [("model", models.surface), ("drawn_model", models.drawn), ("alpha_model", models.alpha), ("agreeing_model", models.agreeing)] {
        text += &format!("{role} = \"{}\"\n{role}_sha256 = \"{}\"\n", m.id, m.sha256);
    }
    text += &format!("treatment = \"{:?}, gentle {}, same {SAME_PICTURE}\"\nfidelity = \"{}\"\n", upscale::TREATMENT, upscale::GENTLE, fidelity::settings());
    // A pack with copies for painted mip levels is another pack: built with the switch on, it
    // starts over, and so does going back.
    if painted_copies() {
        text += &format!("{}\n", sb4_hd::PAINTED_NOTE);
    }
    text
}

/// Whether copies for painted mip levels are made too (see [`hd_levels`]): unless
/// `SB4_PAINTED_HD=0`, as the game asks for them then.
pub fn painted_copies() -> bool {
    sb4_hd::painted_switch()
}

/// The layout version in a pack folder's `build.txt`, if any.
pub fn built_version(pack: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(pack.join(STAMP)).ok()?;
    text.lines().find_map(|l| l.strip_prefix("version = ")?.trim().parse().ok())
}

/// The version a build is for: the game ID of the files the textures were read from, and whether
/// `found` is all of their textures (a build cut short with `--limit` or `--only` makes the
/// pack no more complete for the version than it was).
#[derive(Clone, Copy)]
pub struct For<'a> {
    pub game_id: Option<&'a str>,
    pub whole: bool,
}

/// Whether a build that added to the pack was cut off before all it does was done.
pub fn being_added_to(pack: &Path) -> bool {
    pack.join(sb4_hd::manage::ADDING_NOTE).exists()
}

/// How many textures the pack holds a copy of, of this version's files or another's, counted from the
/// folder: a copy is a texture's own when it is one of `found` or `made.txt` names it (the others are
/// the copies for painted mip levels). A pack without that list has all its copies counted but the
/// painted ones that `found` knows of.
fn textures_in(pack: &Path, found: &[Found]) -> usize {
    let own: std::collections::HashSet<u64> = found.iter().map(|f| f.key).collect();
    let made = read_made(pack);
    let painted: std::collections::HashSet<u64> = if made.is_empty() { found.iter().flat_map(Found::painted_keys).collect() } else { Default::default() };
    let Ok(entries) = std::fs::read_dir(pack) else { return 0 };
    let key_of = |name: &str| name.strip_suffix(".dds").filter(|stem| stem.len() == 16).and_then(|stem| u64::from_str_radix(stem, 16).ok());
    entries
        .flatten()
        .filter_map(|entry| key_of(&entry.file_name().to_string_lossy()))
        .filter(|key| own.contains(key) || made.contains_key(key) || (made.is_empty() && !painted.contains(key)))
        .count()
}

/// The manifest for the pack as it is now, after a build from the textures in `found`: the
/// versions it was made for before stay.
fn manifest_after(pack: &Path, models: &Set, found: &[Found], version: For) -> sb4_hd::Manifest {
    let earlier = sb4_hd::Manifest::parse(&std::fs::read_to_string(pack.join(sb4_hd::MANIFEST)).unwrap_or_default());
    let textures = textures_in(pack, found);
    let mut manifest = sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: models.label(), textures, versions: Vec::new() };
    match (earlier, version.game_id, version.whole) {
        // A pack that did not say which versions it was made for was made for the first.
        (Some(earlier), Some(id), true) => manifest.versions = earlier.with_version(id).versions,
        (Some(earlier), _, _) => manifest.versions = earlier.versions,
        (None, Some(id), true) => manifest.versions = vec![id.to_string()],
        (None, _, _) => {}
    }
    manifest
}

/// The finished pack a pack built beside it (`<pack>.next`) is to take the place of, when it was
/// built the way this build builds. What it holds of textures the new one has not been made
/// for (those of another version's files, which this build did not read) is copied into the
/// new one, so that making the pack again from one version's files never takes the others'
/// copies out of it. Returns how many textures were carried and the versions the old pack was
/// made for. A pack built another way is not carried over: its copies are not this recipe's.
fn carry_over_other_versions(next: &Path, stamp: &str) -> Result<(usize, Vec<String>), String> {
    let name = next.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Some(base) = name.strip_suffix(".next") else { return Ok((0, Vec::new())) };
    let old = next.with_file_name(base);
    let Some(manifest) = sb4_hd::read_manifest(&old) else { return Ok((0, Vec::new())) };
    let built = std::fs::read_to_string(old.join(STAMP)).unwrap_or_default();
    if built != stamp && !carries_over(&built, stamp) {
        return Ok((0, Vec::new()));
    }
    let made_old = read_made(&old);
    let (mut textures, mut copied) = (0, 0usize);
    let mut keys = Vec::new();
    for entry in std::fs::read_dir(&old).map_err(|e| format!("{}: {e}", old.display()))?.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = file.strip_suffix(".dds").or_else(|| file.strip_suffix(".original")) else { continue };
        let Ok(key) = u64::from_str_radix(stem, 16) else { continue };
        if stem.len() != 16 || next.join(&file).exists() {
            continue;
        }
        // (Nor one this build has decided the other way: a copy it left out, by a mark that says
        // the original stays, gets no old copy beside the mark, and a copy it made no old mark.)
        let other = if file.ends_with(".dds") { format!("{stem}.original") } else { format!("{stem}.dds") };
        if next.join(&other).exists() {
            continue;
        }
        std::fs::copy(entry.path(), next.join(format!("{file}.tmp"))).and_then(|_| std::fs::rename(next.join(format!("{file}.tmp")), next.join(&file))).map_err(|e| format!("{file}: {e} ({} -> {})", entry.path().display(), next.display()))?;
        copied += 1;
        if file.ends_with(".dds") && (made_old.contains_key(&key) || made_old.is_empty()) {
            textures += 1;
        }
        // (And the maps of its surface, for the path tracer: this build makes those of its own
        // version's textures alone.)
        for map in [sb4_hd::materials::normal_file(&old, key), sb4_hd::materials::material_file(&old, key)] {
            if let Some(name) = map.file_name().filter(|_| file.ends_with(".dds") && map.is_file()) {
                let (tmp, to) = (next.join(format!("{}.tmp", name.to_string_lossy())), next.join(name));
                std::fs::copy(&map, &tmp).and_then(|_| std::fs::rename(&tmp, &to)).map_err(|e| format!("{}: {e}", to.display()))?;
            }
        }
        keys.push(key);
    }
    // What the list of the maps says of the textures carried, for the maps made after this
    // build to be added to (those of another recipe are made again whole, see `maps::build`).
    if let Some((recipe, entries)) = sb4_hd::materials::read(&old).filter(|_| copied > 0 && sb4_hd::materials::read(next).is_none()) {
        let carried: Vec<_> = entries.into_iter().filter(|e| keys.contains(&e.key)).collect();
        if !carried.is_empty() {
            sb4_hd::materials::write(next, recipe, &carried).map_err(|e| format!("{}: {e}", next.join(sb4_hd::materials::INDEX).display()))?;
        }
    }
    if copied > 0 {
        use std::io::Write;
        // How each was made, for the groups (see [`group_of`]): the old pack's lines for the keys carried.
        let lines: String = std::fs::read_to_string(old.join(MADE))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.split_whitespace().next().and_then(|k| u64::from_str_radix(k, 16).ok()).is_some_and(|k| keys.contains(&k)))
            .map(|line| format!("{line}\n"))
            .collect();
        let mut made = std::fs::OpenOptions::new().create(true).append(true).open(next.join(MADE)).map_err(|e| e.to_string())?;
        made.write_all(lines.as_bytes()).map_err(|e| e.to_string())?;
        eprintln!("[hd-pack] {textures} textures of other versions' files are kept in the new pack ({copied} files)");
    }
    Ok((textures, manifest.made_for()))
}

/// Notes in a finished pack's manifest that it is made for the version `version` too, when the
/// build was of all of that version's textures. For a pack that is up to date already.
pub fn record_version(pack: &Path, version: For) -> Result<(), String> {
    let (Some(id), true) = (version.game_id, version.whole) else { return Ok(()) };
    let Some(manifest) = sb4_hd::read_manifest(pack) else { return Ok(()) };
    if manifest.versions.iter().any(|v| v == id) {
        return Ok(());
    }
    let manifest = manifest.with_version(id);
    write_atomically_text(&pack.join(sb4_hd::MANIFEST), &manifest.to_text())
}

fn write_atomically_text(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// Builds the pack in `pack` for every texture in `found`, of the version `version`.
pub fn build(found: &[Found], up: &Upscaler, pack: &Path, models: &Set, version: For) -> Result<Summary, String> {
    let stamp = stamp(models);
    // (A folder built the same way keeps its manifest while more is made in it: one broken off
    // is shown all the same. The note says that it is not all done, whatever is there.)
    let adding = pack.join(sb4_hd::manage::ADDING_NOTE);
    std::fs::create_dir_all(pack).and_then(|()| std::fs::write(&adding, "A build of the HD texture pack is adding to this folder, or was cut off as it did.\n")).map_err(|e| format!("{}: {e}", adding.display()))?;
    prepare(pack, &stamp)?;

    // How many of the textures are in each group (see `group_of`).
    let mut groups: std::collections::HashMap<_, usize> = std::collections::HashMap::new();
    for f in found {
        *groups.entry(group_of(&f.texture)).or_default() += 1;
    }
    // What the list asks for each; what the pack made another way is made again.
    let asked = asked(found, &crate::reviewed::action);
    let mut summary = Summary { changed: forget_changed(found, pack, &asked)?, ..Summary::default() };

    // What is left to do: the textures without a copy (and not left out), and those with one
    // whose painted copies are missing (a recipe 7 pack's), for which only those are made.
    let mut todo = Vec::new();
    let mut painted_only = std::collections::HashSet::new();
    // (What the folder holds of other versions' textures is not touched: only `found` is looked at.)
    for f in found {
        if file_for(pack, f.key).is_file() {
            if painted_missing(f, pack) {
                painted_only.insert(f.key);
                todo.push(f);
            } else {
                summary.kept += 1;
            }
        } else if left_out_marker(pack, f.key).is_file() {
            summary.left += 1;
        } else {
            todo.push(f);
        }
    }
    let total_texels: u64 = todo.iter().map(|f| f.texture.width as u64 * f.texture.height as u64).sum();
    eprintln!(
        "[hd-pack] {} textures to upscale ({:.1} M texels), {} already done",
        todo.len(),
        total_texels as f64 / 1e6,
        summary.kept
    );

    // Compression and writing run on the processor while the next texture upscales on the GPU.
    let (sender, receiver) = mpsc::sync_channel::<Job>(16);
    let receiver = Arc::new(Mutex::new(receiver));
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 24);
    let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let receiver = Arc::clone(&receiver);
            let failure = Arc::clone(&failure);
            let pack = pack.to_path_buf();
            std::thread::spawn(move || {
                loop {
                    let job = match receiver.lock().unwrap().recv() {
                        Ok(job) => job,
                        Err(_) => return,
                    };
                    let copies = job.painted.iter().map(|(key, levels)| (*key, levels)).chain(job.levels.iter().map(|levels| (job.key, levels)));
                    for (key, levels) in copies {
                        let path = file_for(&pack, key);
                        if let Err(e) = write_atomically(&path, &dds::write(&encode(levels))) {
                            failure.lock().unwrap().get_or_insert(format!("{}: {e}", path.display()));
                            break;
                        }
                    }
                }
            })
        })
        .collect();

    let started = Instant::now();
    // How each copy came to be made, added to `made.txt` in the pack as it is made (a build
    // stopped half-way keeps what it found out): the groups are made alike by it.
    let made_before: std::collections::HashMap<u64, Made> = read_made(pack).into_iter().map(|(key, (made, _))| (key, made)).collect();
    let made_path = pack.join(MADE);
    let made_log = std::fs::OpenOptions::new().create(true).append(true).open(&made_path).map_err(|e| format!("{}: {e}", made_path.display()))?;
    // Several textures are made at once: while one is on the graphics card, the others' work on
    // the processor (cleaning, the checks, the mip levels) goes on, and the card never waits for it.
    let progress = Mutex::new(Progress { summary, made_log, texels_done: 0, textures_done: 0, last_report: Instant::now() });
    let next = AtomicUsize::new(0);
    let room = Room::new(TEXELS_AT_ONCE);
    let stop = AtomicBool::new(false);
    let first_error: Mutex<Option<String>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..MAKERS {
            scope.spawn(|| {
                // (One that ends in a panic, the graphics card gone or out of memory, stops the other.)
                let _stop = StopOnPanic(&stop);
                let sender = sender.clone();
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= todo.len() || stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(e) = failure.lock().unwrap().clone() {
                        first_error.lock().unwrap().get_or_insert(e);
                        stop.store(true, Ordering::Relaxed);
                        return;
                    }
                    let f = todo[i];
                    let texels = f.texture.width as u64 * f.texture.height as u64;
                    let _held = room.take(texels);
                    let result = make_one(f, up, &asked, &made_before, &painted_only, pack, &sender, &progress);
                    let mut progress = progress.lock().unwrap();
                    progress.texels_done += texels;
                    progress.textures_done += 1;
                    if progress.last_report.elapsed().as_secs_f64() >= 5.0 || progress.texels_done == total_texels {
                        progress.last_report = Instant::now();
                        let elapsed = started.elapsed().as_secs_f64();
                        let left = elapsed * (total_texels - progress.texels_done) as f64 / progress.texels_done.max(1) as f64;
                        // Said for the launcher's bar too: the textures done of all there are, the earlier
                        // run's included, in a file beside the pack.
                        let (done, of) = (found.len() - todo.len() + progress.textures_done, found.len());
                        sb4_hd::manage::write_progress(pack, sb4_hd::manage::Progress { done, of });
                        eprintln!(
                            "[hd-pack] {done}/{of} textures, {:.1}/{:.1} M texels, {} so far, about {} left",
                            progress.texels_done as f64 / 1e6,
                            total_texels as f64 / 1e6,
                            minutes(elapsed),
                            minutes(left)
                        );
                    }
                    if let Err(e) = result {
                        first_error.lock().unwrap().get_or_insert(e);
                        stop.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            });
        }
    });
    let Progress { summary, made_log, .. } = progress.into_inner().unwrap();
    let mut summary = summary;
    if let Some(e) = first_error.into_inner().unwrap() {
        drop(sender);
        return Err(e);
    }
    drop(sender);
    for h in handles {
        h.join().map_err(|_| "a compression thread panicked")?;
    }
    drop(made_log);
    // Until every group agrees: a copy made again gentle can come out smooth (the check
    // turned the gentle one down too), and the rest of its group then follows it.
    for _ in 0..4 {
        let again = make_groups_alike(found, &groups, &asked, up, pack)?;
        summary.alike += again;
        if again == 0 {
            break;
        }
    }
    if let Some(e) = failure.lock().unwrap().clone() {
        return Err(e);
    }
    // (Counted from the folder: making a group alike can leave one of it without a copy.)
    let mut manifest = manifest_after(pack, models, found, version);
    let (carried, versions) = carry_over_other_versions(pack, &stamp)?;
    manifest.textures += carried;
    for id in versions {
        if !manifest.versions.contains(&id) {
            manifest.versions.insert(0, id);
        }
    }
    write_atomically_text(&pack.join(sb4_hd::MANIFEST), &manifest.to_text())?;
    std::fs::remove_file(&adding).map_err(|e| format!("{}: {e}", adding.display()))?;
    Ok(summary)
}

/// Sets the flag when the thread that holds this ends in a panic.
struct StopOnPanic<'a>(&'a AtomicBool);

impl Drop for StopOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.store(true, Ordering::Relaxed);
        }
    }
}

/// Makes again, the group's gentlest way, the copies of a group (see [`group_of`]) that came out
/// another way than others of it: the check turned one frame's copy down and not the next's.
/// How many were made again: one pass, and a copy made again can itself come out gentler than
/// asked, so the build repeats it until none is.
fn make_groups_alike(
    found: &[Found],
    groups: &std::collections::HashMap<(String, String, u32, u32, u32), usize>,
    asked: &std::collections::HashMap<u64, Asked>,
    up: &Upscaler,
    pack: &Path,
) -> Result<usize, String> {
    let made: std::collections::HashMap<u64, Made> = read_made(pack).into_iter().map(|(key, (made, _))| (key, made)).collect();
    let mut gentlest: std::collections::HashMap<_, Made> = std::collections::HashMap::new();
    for f in found {
        if let (Some(&m), true) = (made.get(&f.key).filter(|m| **m != Made::Same), file_for(pack, f.key).is_file()) {
            let entry = gentlest.entry(group_of(&f.texture)).or_insert(m);
            *entry = (*entry).max(m);
        }
    }
    let mut again = 0;
    let mut log = String::new();
    for f in found {
        let group = group_of(&f.texture);
        let (Some(&mine), Some(&theirs)) = (made.get(&f.key), gentlest.get(&group)) else { continue };
        if groups[&group] < 2 || mine >= theirs || !file_for(pack, f.key).is_file() {
            continue;
        }
        let level0 = upscale::decode_level(&f.texture, 0);
        let (levels, now) = hd_levels(f, level0, up, theirs.how());
        let path = file_for(pack, f.key);
        match levels {
            Some(chains) => {
                for (key, levels) in &chains.painted {
                    let painted = file_for(pack, *key);
                    write_atomically(&painted, &dds::write(&encode(levels))).map_err(|e| format!("{}: {e}", painted.display()))?;
                }
                write_atomically(&path, &dds::write(&encode(&chains.usual))).map_err(|e| format!("{}: {e}", path.display()))?
            }
            None => {
                for key in f.painted_keys() {
                    let _ = std::fs::remove_file(file_for(pack, key));
                }
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let marker = left_out_marker(pack, f.key);
                std::fs::write(&marker, b"").map_err(|e| format!("{}: {e}", marker.display()))?;
            }
        }
        log += &format!("{:016x} {now:?} {:?}\n", f.key, asked.get(&f.key).copied().unwrap_or(Asked::Network));
        again += 1;
    }
    if !log.is_empty() {
        use std::io::Write;
        let path = pack.join(MADE);
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        file.write_all(log.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(again)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_of_one_animation_are_a_group() {
        let texture = |source: &str, name: &str, width: u32| GameTexture {
            source: source.into(),
            name: name.into(),
            format: 1,
            width,
            height: 32,
            levels: 1,
            wrap_s: sb4_assets::textures::Wrap::Clamp,
            wrap_t: sb4_assets::textures::Wrap::Clamp,
            data: Vec::new(),
            palette: None,
        };
        let a = group_of(&texture("ObjectData/Sea.arc:Sea.bdl", "Wave00", 32));
        assert_eq!(a, group_of(&texture("ObjectData/Sea.arc:Sea.bdl", "Wave13", 32)));
        assert_eq!(group_of(&texture("Font.arc:Menu.brfnt", "Menu.brfnt#0", 32)), group_of(&texture("Font.arc:Menu.brfnt", "Menu.brfnt#12", 32)));
        assert_eq!(group_of(&texture("Eye.arc:Eye.bdl", "Eye.1", 32)), group_of(&texture("Eye.arc:Eye.bdl", "Eye.2", 32)));
        let steam = group_of(&texture("Effect.arc:Particles.jpc", "mr_steam03_ia", 32));
        assert_eq!(steam, group_of(&texture("Effect.arc:Particles.jpc", "mr_steam04_ia", 32)));
        assert_ne!(steam, group_of(&texture("Effect.arc:Particles.jpc", "mr_steam03_i", 32)));
        assert_ne!(steam, group_of(&texture("Effect.arc:Particles.jpc", "mr_smoke03_ia", 32)));
        // Another file, another size or another name is another group.
        assert_ne!(a, group_of(&texture("ObjectData/Lake.arc:Lake.bdl", "Wave00", 32)));
        assert_ne!(a, group_of(&texture("ObjectData/Sea.arc:Sea.bdl", "Wave00", 64)));
        assert_ne!(a, group_of(&texture("ObjectData/Sea.arc:Sea.bdl", "Foam00", 32)));
    }

    fn found(key: u64, name: &str) -> Found {
        let texture = GameTexture {
            source: "ParticleData/Effect.arc:Particles.jpc".into(),
            name: name.into(),
            format: 1,
            width: 32,
            height: 32,
            levels: 1,
            wrap_s: sb4_assets::textures::Wrap::Clamp,
            wrap_t: sb4_assets::textures::Wrap::Clamp,
            data: Vec::new(),
            palette: None,
        };
        Found { key, texture, uses: Vec::new(), others: Vec::new() }
    }

    #[test]
    fn a_changed_list_entry_has_its_texture_made_again_and_no_other() {
        use crate::reviewed::Action;
        let pack = std::env::temp_dir().join(format!("sb4-hd-pack-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pack);
        std::fs::create_dir_all(&pack).unwrap();
        // Two frames of one animation, a texture by itself and one left as it is.
        let textures = [found(1, "mr_steam00_ia"), found(2, "mr_steam01_ia"), found(3, "mr_glow_i"), found(4, "mr_ind_wave_i")];
        for key in [1, 2, 3] {
            std::fs::write(file_for(&pack, key), b"copy").unwrap();
        }
        std::fs::write(file_for(&pack, textures[2].painted_keys()[0]), b"copy").unwrap();
        std::fs::write(left_out_marker(&pack, 4), b"").unwrap();
        std::fs::write(
            pack.join(MADE),
            "0000000000000001 Network Network\n0000000000000002 Network Network\n0000000000000003 Gentle Gentle\n0000000000000004 Same Leave\n",
        )
        .unwrap();
        let then = |key: u64| match key {
            3 => Some(Action::Gentle),
            4 => Some(Action::Leave),
            _ => None,
        };
        // The list as the pack was made with: nothing to do.
        assert!(changed(&textures, &pack, &asked(&textures, &then)).is_empty());
        // One frame listed smooth: both frames of the animation, and nothing else.
        let now = |key: u64| if key == 2 { Some(Action::Smooth) } else { then(key) };
        let words = asked(&textures, &now);
        assert_eq!((words[&1], words[&2], words[&3], words[&4]), (Asked::Smooth, Asked::Smooth, Asked::Gentle, Asked::Leave));
        assert_eq!(changed(&textures, &pack, &words), [1, 2]);
        // An entry taken off the list, and a texture no longer left: those two.
        let fewer = |_: u64| None;
        let words = asked(&textures, &fewer);
        assert_eq!(changed(&textures, &pack, &words), [3, 4]);
        // They are taken out of the pack, their painted copy and marker with them.
        assert_eq!(forget_changed(&textures, &pack, &words), Ok(2));
        assert!(!file_for(&pack, 3).exists() && !file_for(&pack, textures[2].painted_keys()[0]).exists() && !left_out_marker(&pack, 4).exists());
        assert!(file_for(&pack, 1).exists() && file_for(&pack, 2).exists());
        assert!(changed(&textures, &pack, &words).is_empty(), "nothing left of them to make again twice");

        // A pack from before the list's word was recorded: only what cannot have come from it.
        for key in [1, 2, 3] {
            std::fs::write(file_for(&pack, key), b"copy").unwrap();
        }
        std::fs::write(pack.join(MADE), "0000000000000001 Network\n0000000000000002 Smooth\n0000000000000003 Gentle\n").unwrap();
        // Nothing listed: a gentle or smooth copy may have come out so by itself.
        assert!(changed(&textures, &pack, &asked(&textures, &fewer)).is_empty());
        // The animation listed gentle: its frame the networks drew unheld; the smooth one will do.
        let gentle = |key: u64| (key == 1).then_some(Action::Gentle);
        assert_eq!(changed(&textures, &pack, &asked(&textures, &gentle)), [1]);
        // The lone one listed smooth, and then to be left.
        let smooth = |key: u64| (key == 3).then_some(Action::Smooth);
        assert_eq!(changed(&textures, &pack, &asked(&textures, &smooth)), [3]);
        let leave = |key: u64| (key == 3).then_some(Action::Leave);
        assert_eq!(changed(&textures, &pack, &asked(&textures, &leave)), [3]);
        let _ = std::fs::remove_dir_all(&pack);
    }

    /// The launcher says what is there and what a build takes from its own copy of these.
    #[test]
    fn the_launcher_knows_the_recipe_and_the_models_it_downloads() {
        assert_eq!(RECIPE, sb4_hd::manage::PACK_RECIPE, "raise sb4_hd::manage::PACK_RECIPE with RECIPE");
        for id in [crate::models::DEFAULT, crate::models::DEFAULT_DRAWN, crate::models::DEFAULT_ALPHA, crate::models::DEFAULT_AGREEING] {
            let model = crate::models::find(id).unwrap();
            assert!(sb4_hd::manage::MODELS.iter().any(|(file, _)| *file == model.file), "sb4_hd::manage::MODELS lacks {}", model.file);
        }
        assert_eq!(sb4_hd::manage::MODELS.len(), 4);
    }

    /// What decides how a copy comes out and is not written into a pack's `build.txt`: a
    /// change to any of it reaches a finished pack only with a new recipe.
    #[test]
    fn what_the_stamp_does_not_name_changes_only_with_the_recipe() {
        let now = (
            RECIPE,
            fidelity::flat_settings(),
            crate::clean::EDGE,
            crate::clean::LINE,
            crate::clean::NOISE,
            upscale::MOST_DITHER,
            ARBITRARY_MIP,
        );
        let recipe_8 = (8, ((4.0, 16.0), 0.03), (12.0 / 255.0, 32.0 / 255.0), (0.45, 0.8), 0.09, 24.0 / 255.0, 6.0);
        assert_eq!(now, recipe_8, "raise pack::RECIPE with these, and this test's values with it");
    }

    #[test]
    fn how_copies_were_made_is_read_back_last_word_first() {
        let pack = std::env::temp_dir().join(format!("sb4-hd-pack-made-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pack);
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join(MADE), "0000000000000001 Network\n00000000000000ff Gentle Gentle\n0000000000000001 Smooth Network\nnot a line\n0000000000000002 Unknown\n").unwrap();
        let made = read_made(&pack);
        assert_eq!(made.len(), 2);
        assert_eq!((made[&1], made[&0xff]), ((Made::Smooth, Some(Asked::Network)), (Made::Gentle, Some(Asked::Gentle))));
        assert!(Made::Network < Made::Gentle && Made::Gentle < Made::Smooth);
        let _ = std::fs::remove_dir_all(&pack);
    }

    #[test]
    fn two_builds_in_one_folder_take_turns() {
        let pack = std::env::temp_dir().join(format!("sb4-hd-pack-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pack);
        let first = lock(&pack).unwrap();
        let said = lock(&pack).unwrap_err();
        assert!(said.contains("another build") && said.contains("at work"), "{said}");
        drop(first);
        assert!(lock(&pack).is_ok(), "the lock is let go with the file");
        // The file is beside the pack folder, which can be renamed while it is held.
        let held = lock(&pack).unwrap();
        std::fs::create_dir_all(&pack).unwrap();
        let moved = sb4_hd::sibling(&pack, "old");
        std::fs::rename(&pack, &moved).unwrap();
        assert!(sb4_hd::sibling(&pack, "lock").is_file() && !moved.join("pack.lock").exists());
        drop(held);
        let _ = std::fs::remove_dir_all(&moved);
        let _ = std::fs::remove_file(sb4_hd::sibling(&pack, "lock"));
    }

    /// A pack folder: built as `stamp` says, finished or not, with one copy in it.
    fn pack_of(dir: &Path, stamp: &str, finished: bool) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(STAMP), stamp).unwrap();
        std::fs::write(dir.join("0000000000000001.dds"), stamp).unwrap();
        if finished {
            std::fs::write(dir.join(sb4_hd::MANIFEST), sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: stamp.into(), textures: 1, versions: Vec::new() }.to_text()).unwrap();
        }
    }

    /// Which pack is in `dir`: the stamp it was built with, if it is.
    fn is(dir: &Path) -> Option<String> {
        std::fs::read_to_string(dir.join(STAMP)).ok()
    }

    fn hd_folder(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("sb4-hd-pack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pack = root.join("pack");
        (root, pack)
    }

    #[test]
    fn a_pack_built_another_way_is_made_beside_the_finished_one() {
        let (root, pack) = hd_folder("place");
        assert_eq!(place(&pack, "A"), pack, "a first build is in the pack's own folder");
        pack_of(&pack, "A", false);
        assert_eq!(place(&pack, "B"), pack, "one broken off is finished in place");
        pack_of(&pack, "A", true);
        assert_eq!(place(&pack, "A"), pack, "built the same way: added to in place");
        assert_eq!(place(&pack, "B"), root.join("pack.next"));
        // In place, nothing is taken away: not the manifest either. Beside, a stamp that fits
        // is picked up and one that does not is cleared.
        prepare(&pack, "A").unwrap();
        assert!(sb4_hd::is_complete(&pack) && pack.join("0000000000000001.dds").exists());
        let next = root.join("pack.next");
        pack_of(&next, "B", false);
        prepare(&next, "B").unwrap();
        assert!(next.join("0000000000000001.dds").exists());
        prepare(&next, "C").unwrap();
        assert!(!next.join("0000000000000001.dds").exists() && is(&next).as_deref() == Some("C"));
        assert!(is(&pack).as_deref() == Some("A") && sb4_hd::is_complete(&pack), "the finished pack is not touched");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_finished_pack_takes_the_place_of_the_old_one() {
        let (root, pack) = hd_folder("swap");
        let (next, old) = (root.join("pack.next"), root.join("pack.old"));
        pack_of(&pack, "A", true);
        pack_of(&next, "B", false);
        assert_eq!(settle(&pack).unwrap(), None);
        assert_eq!((is(&pack).as_deref(), is(&next)), (Some("A"), Some("B".into())), "not finished: nothing happens");
        pack_of(&next, "B", true);
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("B") && sb4_hd::is_complete(&pack) && !next.exists() && !old.exists());
        assert_eq!(settle(&pack).unwrap(), None, "nothing left to do");

        // A rename refused (a game has a file of the old pack open): both stay, the new one finished.
        pack_of(&next, "C", true);
        let said = sb4_hd::manage::settle_with(&pack, &|from, to| if to.ends_with("pack.old") { Err(std::io::ErrorKind::PermissionDenied.into()) } else { std::fs::rename(from, to) }).unwrap().unwrap();
        assert!(said.contains("pack.next") && said.contains("without making anything again"), "{said}");
        assert!(is(&pack).as_deref() == Some("B") && sb4_hd::is_complete(&pack) && sb4_hd::is_complete(&next) && !old.exists());
        // The second rename refused after the first: the old pack goes back.
        let said = sb4_hd::manage::settle_with(&pack, &|from, to| if from.ends_with("pack.next") { Err(std::io::ErrorKind::PermissionDenied.into()) } else { std::fs::rename(from, to) }).unwrap();
        assert!(said.is_some() && is(&pack).as_deref() == Some("B") && sb4_hd::is_complete(&next) && !old.exists());
        // The next build does it first thing.
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("C") && !next.exists() && !old.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_swap_cut_off_anywhere_is_put_right_by_the_next_build() {
        // After the first rename: no pack, the old one at `.old`, the finished new one at `.next`.
        let (root, pack) = hd_folder("killed1");
        pack_of(&root.join("pack.old"), "A", true);
        pack_of(&root.join("pack.next"), "B", true);
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("B") && sb4_hd::is_complete(&pack) && !root.join("pack.old").exists() && !root.join("pack.next").exists());
        let _ = std::fs::remove_dir_all(&root);
        // After the second: the new pack in place, the old one still to delete (also half-deleted).
        let (root, pack) = hd_folder("killed2");
        pack_of(&pack, "B", true);
        pack_of(&root.join("pack.old"), "A", false);
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("B") && !root.join("pack.old").exists());
        let _ = std::fs::remove_dir_all(&root);
        // Cut off deleting the old one before the second rename was done cannot happen; but a
        // `.old` left beside a pack and a finished `.next` is cleared first.
        let (root, pack) = hd_folder("killed3");
        pack_of(&pack, "A", true);
        pack_of(&root.join("pack.old"), "Z", true);
        pack_of(&root.join("pack.next"), "B", true);
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("B") && !root.join("pack.old").exists() && !root.join("pack.next").exists());
        let _ = std::fs::remove_dir_all(&root);
        // No pack, the old one at `.old` and no finished new one: the old one goes back.
        let (root, pack) = hd_folder("killed4");
        pack_of(&root.join("pack.old"), "A", true);
        pack_of(&root.join("pack.next"), "B", false);
        assert_eq!(settle(&pack).unwrap(), None);
        assert!(is(&pack).as_deref() == Some("A") && sb4_hd::is_complete(&pack) && !root.join("pack.old").exists());
        assert!(is(&root.join("pack.next")).as_deref() == Some("B"), "the build in progress is kept");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn textures_in_the_making_wait_for_room_and_one_large_one_always_gets_it() {
        let room = Room::new(100);
        let big = room.take(1_000_000);
        assert_eq!(*room.left.lock().unwrap(), 0, "a texture larger than the room takes all of it");
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                let _held = room.take(60);
                *room.left.lock().unwrap()
            });
            // It cannot start before the large one is done.
            std::thread::sleep(std::time::Duration::from_millis(50));
            assert!(!waiting.is_finished());
            drop(big);
            assert_eq!(waiting.join().unwrap(), 40);
        });
        assert_eq!(*room.left.lock().unwrap(), 100, "everything is given back");
    }

    #[test]
    fn down2_weights_colour_by_alpha() {
        // A red opaque texel beside three transparent black ones stays red, a quarter opaque.
        let img = Rgba { width: 2, height: 2, pixels: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] };
        let d = down2(&img);
        assert_eq!((d.width, d.height), (1, 1));
        assert_eq!(d.pixels, vec![255, 0, 0, 64]);
        // Odd sizes repeat the last column.
        let img = Rgba { width: 3, height: 1, pixels: [10u8, 10, 10, 255].repeat(3) };
        assert_eq!(down2(&img).width, 1);
    }

    fn models() -> Set {
        let find = |id| crate::models::find(id).unwrap();
        Set {
            surface: find(crate::models::DEFAULT),
            drawn: find(crate::models::DEFAULT_DRAWN),
            alpha: find(crate::models::DEFAULT_ALPHA),
            agreeing: find(crate::models::DEFAULT_AGREEING),
        }
    }

    /// A file of the pack: a copy (`dds`) or the note that a texture is left as it is.
    fn put(dir: &Path, key: u64, extension: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(format!("{key:016x}.{extension}")), extension).unwrap();
    }

    fn manifest_in(dir: &Path) -> sb4_hd::Manifest {
        sb4_hd::Manifest::parse(&std::fs::read_to_string(dir.join(sb4_hd::MANIFEST)).unwrap()).unwrap()
    }

    #[test]
    fn a_build_from_another_versions_files_adds_to_the_pack_and_the_manifest_says_so() {
        let (root, pack) = hd_folder("versions");
        // A pack of today (no `versions` line): 3 textures, made from the first version's files.
        let stamp = stamp(&models());
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join(STAMP), &stamp).unwrap();
        for key in [1, 2, 3] {
            put(&pack, key, "dds");
        }
        std::fs::write(pack.join(sb4_hd::MANIFEST), sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: models().label(), textures: 3, versions: Vec::new() }.to_text()).unwrap();
        // Another version's files hold texture 3 (there already) and 7 and 8 (its own, made now).
        let found = vec![found(3, "Shared"), found(7, "Own7"), found(8, "Own8")];
        prepare(&pack, &stamp).unwrap();
        assert_eq!(is(&pack).as_deref(), Some(stamp.as_str()), "built the same way: kept");
        assert!([1u64, 2, 3].iter().all(|k| pack.join(format!("{k:016x}.dds")).is_file()), "nothing is cleared for being another version's");
        put(&pack, 7, "dds");
        put(&pack, 8, "dds");
        let europe = For { game_id: Some("SB4P01"), whole: true };
        let manifest = manifest_after(&pack, &models(), &found, europe);
        assert_eq!(manifest.textures, 5, "the 3 it had and the 2 made: not just this version's 3");
        assert_eq!(manifest.versions, ["SB4E01", "SB4P01"], "a pack that did not say was made for the first version");
        assert!(manifest.is_made_for("SB4E01") && manifest.is_made_for("SB4P01") && !manifest.is_made_for("SB4J01"));
        // A build cut short (`--limit`) does not claim the version.
        let limited = manifest_after(&pack, &models(), &found, For { game_id: Some("SB4P01"), whole: false });
        assert_eq!((limited.versions.is_empty(), limited.made_for()), (true, vec!["SB4E01".to_string()]), "still as it was said");
        // With the list of how each was made, a copy neither in it nor of these files is one for painted
        // levels; and a copy made again is still one.
        put(&pack, 50, "dds");
        std::fs::write(pack.join("0000000000000003.n.dds"), b"x").unwrap();
        std::fs::write(pack.join(MADE), "0000000000000001 Network Network\n0000000000000002 Network Network\n0000000000000007 Network Network\n0000000000000007 Gentle Network\n").unwrap();
        assert_eq!(manifest_after(&pack, &models(), &found, europe).textures, 5);
        // An up to date pack notes the version without being made again.
        record_version(&pack, europe).unwrap();
        assert_eq!(manifest_in(&pack).versions, ["SB4E01", "SB4P01"]);
        assert_eq!(manifest_in(&pack).textures, 3, "(only the version is written)");
        record_version(&pack, For { game_id: Some("SB4J01"), whole: false }).unwrap();
        assert_eq!(manifest_in(&pack).versions, ["SB4E01", "SB4P01"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_made_beside_the_finished_one_keeps_what_the_other_versions_copies_were() {
        let (root, pack) = hd_folder("keeps-versions");
        let stamp = stamp(&models());
        let next = sb4_hd::sibling(&pack, "next");
        // The finished pack holds texture 1 and 2 of Europe's and America's files, 40 of America's alone; one left as it is.
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join(STAMP), &stamp).unwrap();
        for key in [1, 2, 40] {
            put(&pack, key, "dds");
        }
        put(&pack, 41, "original");
        std::fs::write(pack.join(MADE), "0000000000000001 Network Network\n0000000000000002 Network Network\n0000000000000028 Gentle Network\n0000000000000029 Same Network\n").unwrap();
        std::fs::write(pack.join(sb4_hd::MANIFEST), sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "m".into(), textures: 3, versions: vec!["SB4E01".into()] }.to_text()).unwrap();
        // The new one, made from Europe's files, has 1 and 2 (and 9 of its own).
        for key in [1, 2, 9] {
            put(&next, key, "dds");
        }
        std::fs::write(next.join(STAMP), &stamp).unwrap();
        std::fs::write(next.join(MADE), "0000000000000009 Network Network\n").unwrap();
        let (carried, versions) = carry_over_other_versions(&next, &stamp).unwrap();
        assert_eq!((carried, versions), (1, vec!["SB4E01".to_string()]), "40 is carried, and the note on 41");
        assert!(next.join(format!("{:016x}.dds", 40)).is_file() && next.join(format!("{:016x}.original", 41)).is_file());
        assert_eq!(std::fs::read(next.join(format!("{:016x}.dds", 1))).unwrap(), b"dds", "what the new pack made is not written over");
        assert!(pack.join(format!("{:016x}.dds", 40)).is_file(), "the pack in use is not touched");
        let made = std::fs::read_to_string(next.join(MADE)).unwrap();
        assert!(made.contains("0000000000000028 Gentle") && made.contains("0000000000000029 Same") && made.contains("0000000000000009 Network"), "{made}");
        // A pack built another way is not carried over: its copies are not this recipe's.
        let (_, other) = hd_folder("keeps-versions-other");
        let other_next = sb4_hd::sibling(&other, "next");
        pack_of(&other, "another recipe", true);
        std::fs::create_dir_all(&other_next).unwrap();
        assert_eq!(carry_over_other_versions(&other_next, &stamp).unwrap().0, 0);
        assert!(!other_next.join("0000000000000001.dds").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_a_pack_lacks_of_a_version_is_counted_apart_from_what_is_left_out() {
        let (root, pack) = hd_folder("lacking");
        put(&pack, 1, "dds");
        put(&pack, 2, "original");
        let found = vec![found(1, "A"), found(2, "B"), found(3, "C"), found(4, "OneColour")];
        // 3 and 4 have neither; 4 is of one colour, which is left without either.
        assert_eq!(lacking(&found, &pack, &|f| f.key != 4), (1, 32 * 32));
        assert_eq!(lacking(&found, &pack, &|_| true), (2, 2 * 32 * 32));
        assert_eq!(lacking(&found, &root.join("none"), &|f| f.key != 4), (3, 3 * 32 * 32));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_built_another_way_starts_over() {
        let pack = std::env::temp_dir().join(format!("sb4-hd-pack-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pack);
        std::fs::create_dir_all(&pack).unwrap();
        let stamp = stamp(&models());
        assert!(stamp.contains("recipe = 8\n") && stamp.contains("agreeing_model = "), "{stamp}");
        // A recipe 6 pack: copies, markers, its list of how they were made and its manifest go.
        let older = stamp.replacen("recipe = 8\n", "recipe = 6\n", 1);
        for name in ["0000000000000001.dds", "0000000000000002.original", MADE, sb4_hd::MANIFEST] {
            std::fs::write(pack.join(name), b"x").unwrap();
        }
        std::fs::write(pack.join("notes.txt"), b"mine").unwrap();
        std::fs::write(pack.join(STAMP), &older).unwrap();
        prepare(&pack, &stamp).unwrap();
        let left: Vec<String> = std::fs::read_dir(&pack).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert_eq!(std::fs::read_to_string(pack.join(STAMP)).unwrap(), stamp);
        assert!(pack.join("notes.txt").exists(), "what is not the pack's stays");
        // Built this way: nothing is touched.
        std::fs::write(pack.join("0000000000000001.dds"), b"x").unwrap();
        prepare(&pack, &stamp).unwrap();
        assert!(pack.join("0000000000000001.dds").exists());
        let _ = std::fs::remove_dir_all(&pack);
    }

    /// A recipe 7 pack built the same way otherwise is added to in place: its copies, list and
    /// manifest stay, and it is stamped anew; one built with other models starts over beside it.
    #[test]
    fn a_recipe_7_pack_is_brought_up_to_date_in_place() {
        let pack = std::env::temp_dir().join(format!("sb4-hd-pack-carry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&pack);
        std::fs::create_dir_all(&pack).unwrap();
        let stamp = stamp(&models());
        assert!(stamp.contains(sb4_hd::PAINTED_NOTE), "{stamp}");
        let seven = stamp.replacen("recipe = 8\n", "recipe = 7\n", 1).replacen(&format!("{}\n", sb4_hd::PAINTED_NOTE), "", 1);
        assert!(carries_over(&seven, &stamp) && !carries_over(&stamp, &stamp));
        let other_models = seven.replacen("model = \"", "model = \"x", 1);
        assert!(!carries_over(&other_models, &stamp));
        assert!(!carries_over(&seven.replacen("recipe = 7\n", "recipe = 6\n", 1), &stamp));
        for name in ["0000000000000001.dds", MADE] {
            std::fs::write(pack.join(name), b"x").unwrap();
        }
        let manifest = sb4_hd::Manifest { version: sb4_hd::PACK_VERSION, model: "pbrify-v4".into(), textures: 1, versions: Vec::new() };
        std::fs::write(pack.join(sb4_hd::MANIFEST), manifest.to_text()).unwrap();
        assert!(sb4_hd::is_complete(&pack));
        std::fs::write(pack.join(STAMP), &seven).unwrap();
        assert_eq!(place(&pack, &stamp), pack, "built where it is");
        prepare(&pack, &stamp).unwrap();
        assert!(pack.join("0000000000000001.dds").exists() && pack.join(MADE).exists() && pack.join(sb4_hd::MANIFEST).exists());
        assert_eq!(std::fs::read_to_string(pack.join(STAMP)).unwrap(), stamp);
        std::fs::write(pack.join(STAMP), &other_models).unwrap();
        assert_eq!(place(&pack, &stamp), sb4_hd::sibling(&pack, "next"));
        let _ = std::fs::remove_dir_all(&pack);
    }

    #[test]
    fn a_copy_that_shows_nothing_new_is_the_same_picture() {
        use sb4_assets::textures::Wrap;
        let wrap = (Wrap::Clamp, Wrap::Clamp);
        // A ramp across: drawn larger it is the same ramp, to within a 255th or two.
        let ramp = Rgba { width: 8, height: 2, pixels: (0..16).flat_map(|i| [(i % 8 * 30) as u8, 0, 0, 255]).collect() };
        let plain = upscale::bilinear(&ramp, 4, wrap);
        assert!(same_picture(&ramp, &plain, wrap));
        let mut nudged = plain.clone();
        nudged.pixels[40] = nudged.pixels[40].saturating_add(SAME_PICTURE);
        assert!(same_picture(&ramp, &nudged, wrap));
        // A sharper edge somewhere is a new picture.
        let mut sharper = plain.clone();
        sharper.pixels[40] = sharper.pixels[40].saturating_add(SAME_PICTURE + 1);
        assert!(!same_picture(&ramp, &sharper, wrap));
        assert!(!same_picture(&ramp, &ramp, wrap), "not four times the size");
    }

    #[test]
    fn a_copys_chain_goes_down_to_one_texel() {
        // Cover-weighted for pictures, a plain mean where alpha is brightness.
        let mut texels = vec![0u8; 4 * 2 * 4];
        texels[..4].copy_from_slice(&[200, 0, 0, 255]);
        let small = small_levels(&Rgba { width: 4, height: 2, pixels: texels.clone() }, false);
        assert_eq!(small.iter().map(|l| (l.width, l.height)).collect::<Vec<_>>(), [(2, 1), (1, 1)]);
        assert_eq!(small[1].pixels, [200, 0, 0, 32]);
        let mut star = vec![0u8; 2 * 2 * 4];
        star[..4].fill(255);
        assert_eq!(small_levels(&Rgba { width: 2, height: 2, pixels: star }, true)[0].pixels, [64, 64, 64, 64]);
        assert!(small_levels(&Rgba { width: 1, height: 1, pixels: vec![1, 2, 3, 4] }, false).is_empty());
    }

    #[test]
    fn bc7_round_trips_a_flat_colour() {
        let img = Rgba { width: 6, height: 5, pixels: [200u8, 100, 50, 255].repeat(30) };
        let t = encode(&[img.clone()]);
        assert_eq!(t.levels[0].len(), 2 * 2 * 16);
        let back = dds::level_rgba(&dds::read(&dds::write(&t)).unwrap(), 0).unwrap();
        assert!(back.iter().zip(&img.pixels).all(|(a, b)| a.abs_diff(*b) <= 2), "{back:?}");
    }
}
