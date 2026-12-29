//! `sb4-hd-pack`: builds the HD texture pack from the game's own textures.
#![deny(unsafe_code)]

mod audit;
mod clean;
mod export;
mod fidelity;
mod maps;
mod models;
mod nets;
mod pack;
mod pbr;
mod reviewed;
mod scan;
mod sheet;
mod stock;
mod trial;
mod upscale;
mod weights;

// The BC7 compressor's prebuilt objects (intel_tex_2's ISPC kernels) refer to the C++ runtime's
// exception personality, which nothing else links on Linux: linkers that drop unreferenced
// libraries (rust-lld, the default for Rust on Linux now) then fail on it.
#[cfg(target_os = "linux")]
#[link(name = "stdc++")]
#[allow(unsafe_code)] // An empty block: it only names the library to link.
unsafe extern "C" {}

use sb4_hd::device_lost;
use burn::tensor::{Device, DeviceKind, Tensor, TensorData};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

const USAGE: &str = "\
sb4-hd-pack — HD texture pack builder

USAGE:
  sb4-hd-pack build <game-folder> [--pack <dir>] [--models <dir>] [--model <name>] [--drawn-model <name>]
                    [--alpha-model <name>] [--agreeing-model <name>] [--limit <n>] [--only <text,...>]
                    [--full-precision] [--again]
                         Build the HD texture pack (default folders: hd/pack and hd/models).
                         --drawn-model is the faithful model that draws strong lines; finer
                         detail is kept where it, --model (made for material surfaces) and
                         --agreeing-model all draw it; --alpha-model draws transparency and
                         font glyph sheets.
                         Downloads the models the first time and checks their SHA-256.
                         Resumes where an earlier build stopped; does nothing when up to date.
                         The models run in half precision on a graphics card that can, as long
                         as they draw what they do in full precision on a test picture;
                         --full-precision runs them in full precision all the same (slower).
                         --again makes the whole pack anew beside a finished one, which stays
                         in use until the new one is whole (one begun that way is gone on with)
                         --limit and --only (file or texture names containing any of the texts)
                         build part of the pack, for trying things out
                         The pack is one for every version of the game: a build from another
                         version's files adds that version's own textures to what is there, and
                         the manifest says which versions it was made for
                         --watch-stdin ends the build when its standard input is closed (the
                         launcher that started it has ended)
  sb4-hd-pack audit <game-folder> [--pack <dir>] [--worst <n>] [--min-detail <0-255>] [--sheets <out-folder>] [--by-excess] [--spread] [--only <text,...>]
                         Compare each HD copy, at the original's size, with the original, and list
                         the textures whose fine detail (grain, dither) it kept least, or with
                         --by-excess those it strayed from most; --sheets lays them out side by
                         side, the original drawn larger and then the copy. On a pack built before
                         the fidelity pass (layout 2), this shows what the pass would do with each
                         copy, and the sheets show its result too; on a newer pack, what it did,
                         and which textures it left out. --only audits just the textures whose
                         file or name (or key) contains any of the texts
  sb4-hd-pack export <game-folder> <out-folder> [--only <text,...>]
                         Write every texture in the game's files as a PNG, named as a texture
                         pack in the Dolphin emulator's format names its file for it, for making
                         such a pack (a folder outside the repository: the pictures are game
                         data). A texture with painted smaller levels is written with them
                         (`_arb`, `_mip<n>`); index.tsv lists each file with where it is stored.
                         A folder that already holds an export is filled in: files there are
                         left as they are, and index.tsv keeps their lines and gains the new
  sb4-hd-pack maps <game-folder> [--pack <dir>] [--limit <n>] [--only <text,...>] [--sheets <out-folder>]
                         Make what the path tracer tells each surface's material by, beside its
                         colour: a normal map (<key>.n.dds) and a material map (<key>.m.dds:
                         roughness, metallic, hollows, light of its own) for the textures that
                         are a surface's colour, and materials.txt, which lists every texture.
                         Made from the pack's finished copies and from what the game calls each
                         texture, on the processor: no model, no download. Makes what is missing
                         or whose colour copy changed; does nothing when up to date. --sheets
                         writes each texture's colour and maps side by side as PNG instead,
                         to look at
  sb4-hd-pack missing <game-folder> [--pack <dir>]
                         Say how many of the textures in the game's files the pack has no copy for
                         and would make (and how many texels they hold): `missing <n> of <m>
                         textures, <t> M texels, <game id>`. The launcher asks it of a pack made
                         from another version's files, to tell what making this version's own adds
  sb4-hd-pack models     List the models the pack can be built with
  sb4-hd-pack kits [--dir <dir>] [--all | <kit>...] [--list]
                         Fetch the upscaler kits the game has bindings for (default folder:
                         hd/kits), or with --all every kit, or those named; each file is checked
                         against its pin and kept only if it matches. --list lists the kits
                         instead
  sb4-hd-pack list <game-folder> [text]
                         List the distinct textures (those whose file or name contains <text>)
  sb4-hd-pack stock <game-folder> [pack-dir]
                         One line per distinct texture: where it is held, its format and size, what
                         the pack holds for it (a copy, left as it is and why, nothing), and whether
                         its mip levels are painted
  sb4-hd-pack try <game-folder> <out-folder> [--keys <file>] [--only <text,...>] [--pack <dir>] [--rows <n>] --v <way>...
                         Make the copies of some textures several ways and lay them out side by
                         side after the original (and the copy in --pack). A way is
                         label=model:turns:gate:floor:range:floor:dither (see `clean`); model `rule`
                         is the build's own way (give it the build's treatment, 1:2:1:0.15:2:2.5),
                         `rule+<model>` with one more network agreeing, `gentle` that held closer,
                         `smooth` the plain smooth enlargement, and models joined by `+` what
                         those networks agree on; `/<model>` after any of them names the network
                         for transparency (one in place of the build's for `rule` and `gentle`)
  sb4-hd-pack find <game-folder> <bytes-file>...
                         Say which of the game's files (inside archives too) hold the bytes of each
                         given file: where a texture the game binds comes from
  sb4-hd-pack compare <game-folder> <out-folder> <samples.txt> [--alpha <model-file>] <model-file>...
                         Upscale sample textures with each model and lay them out side by side.
                         Each line of samples.txt is `<text in the file path>|<texture name>`.
                         Transparency and glyph sheets go through --alpha, else each model itself
  sb4-hd-pack raw <model> <input.f32> <height> <width> <output.f32>
                         Run a model on raw 32-bit floats [3, H, W] (for checking against a reference)
  sb4-hd-pack bench <model> [size]
                         Time a model on a size x size input";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // A build is made by a process of its own, started again where the graphics driver reset
    // under it (see `supervise`).
    if args.first().is_some_and(|a| a == "build") && std::env::var_os(WORKER).is_none() {
        return supervise(&args);
    }
    outcome(run(&args))
}

/// Set in the process that makes the pack, which the first one starts and watches.
const WORKER: &str = "SB4_HD_WORKER";
/// The largest side of a tile the networks are run on, before its border (`SB4_HD_TILE`).
const TILE: &str = "SB4_HD_TILE";
/// The largest piece of GPU work, in multiply-adds (see `nets::dispatch`).
const DISPATCH: &str = "SB4_HD_DISPATCH_MACS";

/// The ways a build is made, each after the one before lost the graphics device: tiles of this
/// side, pieces of GPU work this many times shorter, and whether in full precision. A driver
/// resets a card whose work runs past its limit (AMD's on Windows: "the driver timed out", two
/// seconds), and the device is gone for the process; another may have half-precision kernels
/// that fail. What was made stays: each build goes on where the one before stopped.
const WAYS: [(u32, usize, bool); 3] = [(256, 1, false), (128, 4, false), (64, 16, true)];
/// How many more times the last way is tried while each try gets on (see [`next_try`]).
const MORE_TRIES: usize = 20;
/// How long a try works (from when its models are ready) to count as getting on, whatever its
/// last report said: textures are said done only every five seconds.
const WORKED: std::time::Duration = std::time::Duration::from_secs(30);
/// How long the driver is given to finish its reset before the next try.
const AFTER_RESET: std::time::Duration = std::time::Duration::from_secs(3);

/// Whether a line the build wrote says its graphics card had no memory left for a piece of work.
fn out_of_memory(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    ["out of device memory", "out_of_device_memory", "out-of-memory", "out of memory", "outofmemory"].iter().any(|said| line.contains(said))
}

/// The textures done, as a line of the build's says it (`[hd-pack] 120/3300 textures, ...`).
fn textures_done(line: &str) -> Option<usize> {
    let rest = line.strip_prefix("[hd-pack] ")?;
    let (done, rest) = rest.split_once('/')?;
    rest.split_once(' ').filter(|(of, words)| of.parse::<usize>().is_ok() && words.starts_with("textures"))?;
    done.parse().ok()
}

// Honour the user's tile ceiling in the supervisor as well as the worker.
// Start small enough to avoid known driver timeouts on the first attempt.
fn first_way(limit: u32) -> usize {
    WAYS.iter().position(|&(size, _, _)| size <= limit).unwrap_or(WAYS.len() - 1)
}

/// Makes the pack in a process of this program's own and watches it: where its graphics device
/// is lost (the driver reset) or its memory runs out, it is started again the next way of
/// [`WAYS`], and the last way again while each try makes more textures. Anything else it ends with ends this too, its exit
/// code passed on. Its input is this one's (`--watch-stdin`), and what it says is said as it is.
fn supervise(args: &[String]) -> ExitCode {
    let Ok(me) = std::env::current_exe() else { return outcome(run(args)) };
    let dispatch = std::env::var(DISPATCH).ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(nets::DISPATCH_MACS);
    let limit = std::env::var(TILE).ok().and_then(|v| v.parse().ok()).filter(|v| (32..=256).contains(v)).unwrap_or(256);
    let (mut way, mut more, mut best) = (first_way(limit), 0, None::<usize>);
    loop {
        let (tile, shorter, full) = WAYS[way];
        let tile = tile.min(limit);
        let mut command = Command::new(&me);
        command.args(args).env(WORKER, "1").env(TILE, tile.to_string()).stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::piped());
        if shorter > 1 && dispatch > 0 {
            command.env(DISPATCH, (dispatch / shorter).max(1).to_string());
        }
        if full && !args.iter().any(|a| a == "--full-precision") {
            command.arg("--full-precision");
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(e) => {
                eprintln!("error: the build could not be started: {e}");
                return ExitCode::FAILURE;
            }
        };
        let (mut lost, mut short, mut done, mut ready) = (false, false, None::<usize>, None::<Instant>);
        if let Some(pipe) = child.stderr.take() {
            let mut reader = std::io::BufReader::new(pipe);
            let mut bytes = Vec::new();
            while reader.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
                let line = String::from_utf8_lossy(&bytes);
                lost |= device_lost(&line);
                short |= out_of_memory(&line);
                if line.starts_with("[hd-pack] models ready") {
                    ready = Some(Instant::now());
                }
                if let Some(n) = textures_done(line.trim_end()) {
                    done = Some(done.map_or(n, |d| d.max(n)));
                }
                let mut err = std::io::stderr().lock();
                let _ = err.write_all(&bytes);
                let _ = err.flush();
                bytes.clear();
            }
        }
        let status = match child.wait() {
            Ok(status) => status,
            Err(e) => {
                eprintln!("error: the build could not be waited for: {e}");
                return ExitCode::FAILURE;
            }
        };
        if status.success() {
            return ExitCode::SUCCESS;
        }
        if !lost && !short {
            return ExitCode::from(status.code().and_then(|c| u8::try_from(c).ok()).filter(|&c| c != 0).unwrap_or(1));
        }
        let worked = ready.is_some_and(|at| at.elapsed() >= WORKED);
        let next = next_try(way, more, best, done, worked);
        best = best.max(done);
        if let Some((next_way, next_more)) = next {
            (way, more) = (next_way, next_more);
        } else if !lost {
            eprintln!(
                "error: the graphics card's memory ran out again, with the smallest pieces of work; \
                 the textures made are kept: close other programs that use the graphics card, then build again"
            );
            return ExitCode::FAILURE;
        } else {
            eprintln!(
                "error: the graphics driver reset again (the device was lost), with the smallest pieces of work; \
                 the textures made are kept: update the graphics driver, then build again"
            );
            return ExitCode::FAILURE;
        }
        let (tile, _, full) = WAYS[way];
        let tile = tile.min(limit);
        eprintln!(
            "[hd-pack] {} as textures were made: going on where the build stopped, \
             with tiles of {tile} texels and shorter pieces of work{}",
            if lost { "the graphics driver reset (the device was lost)" } else { "the graphics card's memory ran out" },
            if full { ", in full precision" } else { "" }
        );
        std::thread::sleep(AFTER_RESET);
    }
}

/// After a try made the way `way` (the `more`th time again at the last) lost the device, having
/// got to `done` textures where the best before got to `best`, or having `worked` [`WORKED`] or
/// longer: the way of the next try and how many times the last way has been tried again, or none.
fn next_try(way: usize, more: usize, best: Option<usize>, done: Option<usize>, worked: bool) -> Option<(usize, usize)> {
    // Allow one unreported interval. Further resets on the same texture
    // must not cause twenty more driver resets just because loading took time.
    let made_more = (worked && more == 0) || done.is_some_and(|d| d > best.unwrap_or(0));
    if way + 1 < WAYS.len() {
        Some((way + 1, more))
    } else if made_more && more < MORE_TRIES {
        Some((way, more + 1))
    } else {
        None
    }
}

fn outcome(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The GPU the networks run on: the default Vulkan device, or on macOS wgpu's (Metal), whose
/// kernels are WGSL: Burn's Metal device, with its own MSL, failed on the first kernel on an M4
/// (issue 21, where the wgpu path was confirmed on an M4).
#[cfg(not(target_os = "macos"))]
fn gpu() -> Device {
    Device::vulkan(DeviceKind::DefaultDevice)
}

#[cfg(target_os = "macos")]
fn gpu() -> Device {
    Device::wgpu(DeviceKind::DefaultDevice)
}

fn load_net(path: &str, device: &Device) -> Result<nets::Net, String> {
    let w = weights::Weights::load(Path::new(path))?;
    let net = nets::Net::load(&w, device)?;
    eprintln!("{path}: {} {}x", net.kind(), net.scale());
    Ok(net)
}

fn run(args: &[String]) -> Result<(), String> {
    let arg = |i: usize| args.get(i).map(String::as_str).ok_or_else(|| USAGE.to_string());
    match args.first().map(String::as_str) {
        Some("raw") => {
            let device = gpu();
            let net = load_net(arg(1)?, &device)?;
            let bytes = std::fs::read(arg(2)?).map_err(|e| e.to_string())?;
            let h: usize = arg(3)?.parse().map_err(|_| "bad height")?;
            let w: usize = arg(4)?.parse().map_err(|_| "bad width")?;
            let values: Vec<f32> = bytes.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
            if values.len() != 3 * h * w {
                return Err(format!("{} values, expected {}", values.len(), 3 * h * w));
            }
            let x = Tensor::<4>::from_data(TensorData::new(values, [1, 3, h, w]), &device);
            let y = net.forward(x);
            let out: Vec<f32> = y.into_data().convert::<f32>().try_into_vec::<f32>().map_err(|e| format!("{e:?}"))?;
            let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(arg(5)?, bytes).map_err(|e| e.to_string())
        }
        Some("list") => {
            let root = scan::game_root(Path::new(arg(1)?)).ok_or("no game files (sys/main.dol and files/) there")?;
            let filter = args.get(2).map(|f| f.to_ascii_lowercase());
            let found = scan::scan(&root);
            let mut texels = 0u64;
            for f in &found {
                let t = &f.texture;
                texels += t.width as u64 * t.height as u64;
                let place = format!("{}|{}", t.source, t.name);
                if filter.as_ref().is_some_and(|q| !place.to_ascii_lowercase().contains(q)) {
                    continue;
                }
                println!(
                    "{:016x} {place} fmt {} {}x{} levels {} wrap {:?}/{:?} uses {}",
                    f.key, t.format, t.width, t.height, t.levels, t.wrap_s, t.wrap_t, f.uses.len()
                );
            }
            eprintln!("{} distinct textures, {:.1} M texels", found.len(), texels as f64 / 1e6);
            Ok(())
        }
        Some("missing") => missing(args),
        Some("stock") => {
            let root = scan::game_root(Path::new(arg(1)?)).ok_or("no game files (sys/main.dol and files/) there")?;
            let pack = args.get(2).map(String::as_str).unwrap_or("hd/pack");
            print!("{}", stock::table(&scan::scan(&root), Path::new(pack)));
            Ok(())
        }
        Some("try") => try_command(args),
        Some("find") => find(arg(1)?, &args[2..]),
        Some("compare") => compare(args),
        Some("audit") => audit_command(args),
        Some("export") => export::command(args),
        Some("build") => build(args),
        Some("maps") => maps_command(args),
        Some("kits") => sb4_kits::command(&args[1..]),
        Some("models") => {
            for m in models::MODELS {
                let default = match m.id {
                    id if id == models::DEFAULT => " (default for surfaces)",
                    id if id == models::DEFAULT_DRAWN => " (default for drawn art)",
                    id if id == models::DEFAULT_ALPHA => " (default for transparency)",
                    id if id == models::DEFAULT_AGREEING => " (default second faithful model)",
                    _ => "",
                };
                println!("{:<24} {}{default}", m.id, m.about);
            }
            Ok(())
        }
        Some("bench") => {
            let device = gpu();
            let net = load_net(arg(1)?, &device)?;
            let size: usize = args.get(2).map(|s| s.parse()).transpose().map_err(|_| "bad size")?.unwrap_or(128);
            let values: Vec<f32> = (0..3 * size * size).map(|i| ((i * 7919) % 255) as f32 / 255.0).collect();
            for run in 0..4 {
                let x = Tensor::<4>::from_data(TensorData::new(values.clone(), [1, 3, size, size]), &device);
                let t = Instant::now();
                let y = net.forward(x);
                let out: Vec<f32> = y.into_data().convert::<f32>().try_into_vec::<f32>().map_err(|e| format!("{e:?}"))?;
                let s = t.elapsed().as_secs_f64();
                eprintln!(
                    "run {run}: {size}x{size} in {:.3} s ({:.0} input pixels/s, checksum {:.3})",
                    s,
                    (size * size) as f64 / s,
                    out.iter().map(|v| *v as f64).sum::<f64>() / out.len() as f64
                );
            }
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

/// Upscales the textures `samples.txt` names with each model, and writes the results side by side
/// (first column: the original drawn larger with bilinear filtering, as the console would).
fn compare(args: &[String]) -> Result<(), String> {
    let [_, game, out, samples, rest @ ..] = args else { return Err(USAGE.into()) };
    let (alpha, models) = match rest {
        [flag, path, models @ ..] if flag == "--alpha" => (Some(path), models),
        models => (None, models),
    };
    if models.is_empty() {
        return Err(USAGE.into());
    }
    let root = scan::game_root(Path::new(game)).ok_or("no game files (sys/main.dol and files/) there")?;
    let out = Path::new(out);
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let wanted: Vec<(String, String)> = std::fs::read_to_string(samples)
        .map_err(|e| format!("{samples}: {e}"))?
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| l.split_once('|').map(|(a, b)| (a.trim().to_string(), b.trim().to_string())))
        .collect();
    let found = scan::scan(&root);
    let mut picked = Vec::new();
    for (file, name) in &wanted {
        match found.iter().find(|f| f.texture.source.contains(file.as_str()) && f.texture.name == *name) {
            Some(f) => picked.push(f),
            None => eprintln!("not found: {file}|{name}"),
        }
    }
    let device = gpu();
    let alpha_net = alpha.map(|path| load_net(path, &device)).transpose()?;
    let originals: Vec<upscale::Rgba> = picked.iter().map(|f| upscale::decode_level(&f.texture, 0)).collect();
    let mut columns: Vec<Vec<upscale::Rgba>> = vec![originals
        .iter()
        .zip(&picked)
        .map(|(img, f)| upscale::bilinear(img, 4, (f.texture.wrap_s, f.texture.wrap_t)))
        .collect()];
    for model in models {
        let net = load_net(model, &device)?;
        if alpha_net.as_ref().is_some_and(|a| a.scale() != net.scale()) {
            return Err(format!("{model} and the --alpha model upscale by different amounts"));
        }
        let up = upscale::Upscaler { net: &net, drawn_net: &net, alpha_net: &net, device: &device, pad: 16, tile: 256, treatment: clean::Treatment::RAW, agreeing: Vec::new() };
        let alpha = alpha_net.as_ref().unwrap_or(&net);
        let started = Instant::now();
        let mut column = Vec::new();
        for (img, f) in originals.iter().zip(&picked) {
            let t = &f.texture;
            column.push(up.upscale_with(img, upscale::kind_of(t, &f.uses, img), (t.wrap_s, t.wrap_t), &[&net], &[alpha]));
        }
        eprintln!("  {} textures in {:.1} s", column.len(), started.elapsed().as_secs_f64());
        columns.push(column);
    }
    // Full-size results, one file per texture and column.
    for (i, f) in picked.iter().enumerate() {
        for (c, column) in columns.iter().enumerate() {
            sheet::write_png(&out.join(format!("{i:02}-{c}.png")), &column[i])?;
        }
        println!("{i:02}: {}|{} ({}x{}, format {})", f.texture.source, f.texture.name, f.texture.width, f.texture.height, f.texture.format);
    }
    // Sheets of six rows, each texture cut to its busiest 128 x 128 texels (512 x 512 shown).
    for (n, chunk) in (0..picked.len()).collect::<Vec<_>>().chunks(6).enumerate() {
        let mut s = sheet::Sheet::new();
        for &i in chunk {
            let (x, y, w, h) = sheet::busiest_window(&originals[i], 128);
            s.push_row(columns.iter().map(|col| sheet::crop(&col[i], x * 4, y * 4, w * 4, h * 4)).collect());
        }
        sheet::write_png(&out.join(format!("sheet-{n}.png")), &s.render())?;
    }
    Ok(())
}

/// `audit`: lists the textures whose HD copies kept the least of their fine detail, or strayed
/// furthest from their originals, and what the fidelity pass makes of them.
fn audit_command(args: &[String]) -> Result<(), String> {
    let mut game = None;
    let mut pack_dir = "hd/pack".to_string();
    let mut worst = 40usize;
    let mut min_detail = 2.0f32;
    let mut sheets: Option<String> = None;
    let mut by_excess = false;
    let mut spread = false;
    let mut only: Vec<String> = Vec::new();
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--pack" => pack_dir = value()?,
            "--worst" => worst = value()?.parse().map_err(|_| "bad --worst")?,
            "--min-detail" => min_detail = value()?.parse().map_err(|_| "bad --min-detail")?,
            "--sheets" => sheets = Some(value()?),
            "--by-excess" => by_excess = true,
            "--spread" => spread = true,
            "--only" => only = only_texts(&value()?),
            other if !other.starts_with("--") && game.is_none() => game = Some(other.to_string()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let root = scan::game_root(Path::new(&game.ok_or(USAGE)?)).ok_or("no game files (sys/main.dol and files/) there")?;
    let mut found = scan::scan(&root);
    keep_only(&mut found, &only);
    let pack = Path::new(&pack_dir);
    // A pack from before the fidelity pass holds the network's own copies.
    let raw = pack::built_version(pack).is_some_and(|v| v < 3);
    let started = Instant::now();
    let audits = audit::audit_all(&found, pack);
    eprintln!(
        "{} copies audited in {:.0} s ({})",
        audits.len(),
        started.elapsed().as_secs_f64(),
        if raw { "the network's own, from before the fidelity pass" } else { "as the fidelity pass left them" }
    );
    if !raw {
        let left_out: Vec<&scan::Found> = found.iter().filter(|f| pack::left_out_marker(pack, f.key).is_file()).collect();
        eprintln!("  left out by the fidelity pass (the game keeps the original): {}", left_out.len());
        for f in left_out {
            println!("{:016x} left out  {}|{}", f.key, f.texture.source, f.texture.name);
        }
    }
    for (low, high) in [(0.0, 0.25), (0.25, 0.5), (0.5, 0.75), (0.75, 1.0), (1.0, f32::INFINITY)] {
        let n = audits.iter().filter(|a| a.measure.detail >= min_detail && (low..high).contains(&a.measure.kept)).count();
        eprintln!("  fine detail kept {low:.2} to {high:.2}: {n}");
    }
    for (low, high) in [(f32::NEG_INFINITY, 2.0), (2.0, 4.0), (4.0, 6.0), (6.0, 8.0), (8.0, 12.0), (12.0, f32::INFINITY)] {
        let n = audits.iter().filter(|a| (low..high).contains(&a.measure.excess)).count();
        eprintln!("  difference beyond plain magnification {low} to {high}: {n}");
    }
    let mut ranked: Vec<&audit::Audit> = if by_excess {
        let mut r: Vec<_> = audits.iter().collect();
        r.sort_by(|a, b| b.measure.excess.total_cmp(&a.measure.excess));
        r
    } else {
        let mut r: Vec<_> = audits.iter().filter(|a| a.measure.detail >= min_detail).collect();
        r.sort_by(|a, b| a.measure.kept.total_cmp(&b.measure.kept));
        r
    };
    if spread && worst > 0 {
        // Evenly spaced through the whole list instead of its worst end.
        let step = ranked.len().div_ceil(worst).max(1);
        ranked = ranked.into_iter().step_by(step).collect();
    }
    ranked.truncate(worst);
    // What the fidelity pass does with a copy of the network's own.
    let verdict = |m: &fidelity::Measure| match m.refusal() {
        _ if !raw => "kept",
        Some(fidelity::Refusal::Noise) => "noise",
        Some(fidelity::Refusal::Redrawn) => "redrawn",
        Some(fidelity::Refusal::Size) => "size",
        None if m.kept < fidelity::GRAIN_LOST => "grain",
        None => "colour",
    };
    for a in &ranked {
        let (f, m) = (&found[a.index], &a.measure);
        let t = &f.texture;
        println!(
            "{:016x} {:7} kept {:.2} detail {:5.1} diff {:5.1} excess {:5.1} noise {:.2}  {}|{} fmt {} {}x{} wrap {:?}/{:?}",
            f.key, verdict(m), m.kept, m.detail, m.difference, m.excess, m.noise, t.source, t.name, t.format, t.width, t.height, t.wrap_s, t.wrap_t
        );
    }
    if let Some(out) = sheets {
        // Rows of the original magnified and the copy; for the network's own copies, also what
        // the fidelity pass makes of them (the original magnified again where it refuses them).
        let out = Path::new(&out);
        std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
        for (n, chunk) in ranked.chunks(8).enumerate() {
            let mut s = sheet::Sheet::new();
            for a in chunk {
                let f = &found[a.index];
                let t = &f.texture;
                let wrap = (t.wrap_s, t.wrap_t);
                let original = upscale::decode_level(t, 0);
                let Some(copy) = audit::copy_of(pack, f) else { continue };
                let big = upscale::bilinear(&original, 4, wrap);
                let mut row = vec![big.clone(), copy.clone()];
                if raw {
                    let kind = upscale::kind_of(t, &f.uses, &original);
                    row.push(fidelity::true_to(&original, copy.clone(), kind, wrap).unwrap_or_else(|_| big.clone()));
                    let _ = kind;
                }
                let (x, y, w, h) = sheet::busiest_window(&original, 64);
                s.push_row(row.iter().map(|i| sheet::crop(i, x * 4, y * 4, w * 4, h * 4)).collect());
                let name = format!("{:016x}", f.key);
                sheet::write_png(&out.join(format!("{name}-original.png")), &original)?;
                sheet::write_png(&out.join(format!("{name}-copy.png")), &copy)?;
                if let Some(fixed) = row.get(2) {
                    sheet::write_png(&out.join(format!("{name}-fixed.png")), fixed)?;
                }
            }
            sheet::write_png(&out.join(format!("sheet-{n}.png")), &s.render())?;
        }
    }
    Ok(())
}

/// `try`: copies of some textures made several ways, side by side (see [`trial`]).
fn try_command(args: &[String]) -> Result<(), String> {
    let (mut game, mut out) = (None, None);
    let mut pack: Option<String> = None;
    let mut models_dir = "hd/models".to_string();
    let mut only: Vec<String> = Vec::new();
    let mut keys: Option<String> = None;
    let mut variants = Vec::new();
    let mut rows = 6usize;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--pack" => pack = Some(value()?),
            "--models" => models_dir = value()?,
            "--only" => only = only_texts(&value()?),
            "--keys" => keys = Some(value()?),
            "--rows" => rows = value()?.parse().map_err(|_| "bad --rows")?,
            "--v" => variants.push(trial::Variant::parse(&value()?)?),
            other if !other.starts_with("--") && game.is_none() => game = Some(other.to_string()),
            other if !other.starts_with("--") && out.is_none() => out = Some(other.to_string()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let root = scan::game_root(Path::new(&game.ok_or(USAGE)?)).ok_or("no game files (sys/main.dol and files/) there")?;
    let out = out.ok_or(USAGE)?;
    let mut found = scan::scan(&root);
    keep_only(&mut found, &only);
    // A file of keys, one at the start of each line, in the order to lay them out.
    let picked: Vec<&scan::Found> = match keys {
        Some(file) => {
            let text = std::fs::read_to_string(&file).map_err(|e| format!("{file}: {e}"))?;
            let wanted: Vec<u64> = text.lines().filter_map(|l| u64::from_str_radix(l.split_whitespace().next()?, 16).ok()).collect();
            wanted.iter().filter_map(|k| found.iter().find(|f| f.key == *k)).collect()
        }
        None => found.iter().collect(),
    };
    eprintln!("{} textures, {} ways", picked.len(), variants.len());
    trial::run(&picked, &variants, pack.as_deref().map(Path::new), Path::new(&models_dir), Path::new(&out), rows, &gpu())
}

/// `find`: which of the game's files hold the bytes of each of `needles` (files of raw bytes),
/// looking inside Yaz0 and archives.
fn find(game: &str, needles: &[String]) -> Result<(), String> {
    use sb4_assets::{archive::Archive, yaz0};
    let root = scan::game_root(Path::new(game)).ok_or("no game files (sys/main.dol and files/) there")?;
    let needles: Vec<(String, Vec<u8>)> =
        needles.iter().map(|path| std::fs::read(path).map(|bytes| (path.clone(), bytes)).map_err(|e| format!("{path}: {e}"))).collect::<Result<_, _>>()?;
    if needles.is_empty() {
        return Err(USAGE.into());
    }
    if let Some((empty, _)) = needles.iter().find(|(_, bytes)| bytes.is_empty()) {
        return Err(format!("{empty} is empty: nothing to look for"));
    }
    fn look(name: &str, bytes: Vec<u8>, depth: usize, needles: &[(String, Vec<u8>)], found: &mut Vec<String>) {
        let Some(data) = yaz0::decode_if_needed(bytes) else { return };
        for (needle, wanted) in needles {
            // The first 32 bytes lead; a whole match is then checked.
            let lead = &wanted[..wanted.len().min(32)];
            if let Some(at) = data.windows(lead.len()).position(|w| w == lead).filter(|at| data[*at..].starts_with(wanted)) {
                found.push(format!("{needle}: in {name} at {at:#x}"));
            }
        }
        if depth < 8 && matches!(data.get(..4), Some(b"RARC") | Some([0x55, 0xAA, 0x38, 0x2D])) {
            if let Some(archive) = Archive::open(data) {
                for file in &archive.files {
                    look(&format!("{name}:{}", file.path), archive.bytes(file).to_vec(), depth + 1, needles, found);
                }
            }
        }
    }
    fn walk(dir: &Path, needles: &[(String, Vec<u8>)], found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needles, found);
            } else if let Ok(bytes) = std::fs::read(&path) {
                look(&path.to_string_lossy(), bytes, 0, needles, found);
            }
        }
    }
    let mut found = Vec::new();
    walk(&root, &needles, &mut found);
    found.sort();
    for line in &found {
        println!("{line}");
    }
    for (needle, _) in needles.iter().filter(|(needle, _)| !found.iter().any(|line| line.starts_with(&format!("{needle}:")))) {
        println!("{needle}: in none of the game's files");
    }
    Ok(())
}

/// The texts of an `--only` list, lowercased.
fn only_texts(list: &str) -> Vec<String> {
    list.split(',').map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// Keeps the textures whose file, name or key contains any of `only` (all of them when empty).
fn keep_only(found: &mut Vec<scan::Found>, only: &[String]) {
    if only.is_empty() {
        return;
    }
    found.retain(|f| {
        let place = format!("{:016x} {}|{}", f.key, f.texture.source, f.texture.name).to_ascii_lowercase();
        only.iter().any(|t| place.contains(t.as_str()))
    });
}

/// `build`: the whole pack, resumably.
fn build(args: &[String]) -> Result<(), String> {
    let mut game = None;
    let mut pack_dir = "hd/pack".to_string();
    let mut models_dir = "hd/models".to_string();
    let mut model_id = models::DEFAULT.to_string();
    let mut drawn_id = models::DEFAULT_DRAWN.to_string();
    let mut alpha_id = models::DEFAULT_ALPHA.to_string();
    let mut agreeing_id = models::DEFAULT_AGREEING.to_string();
    let mut limit = usize::MAX;
    let mut only: Vec<String> = Vec::new();
    let mut full_precision = false;
    let mut again = false;
    let mut watch_stdin = false;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--full-precision" => full_precision = true,
            "--again" => again = true,
            "--watch-stdin" => watch_stdin = true,
            "--pack" => pack_dir = value()?,
            "--models" => models_dir = value()?,
            "--model" => model_id = value()?,
            "--drawn-model" => drawn_id = value()?,
            "--alpha-model" => alpha_id = value()?,
            "--agreeing-model" => agreeing_id = value()?,
            "--limit" => limit = value()?.parse().map_err(|_| "bad --limit")?,
            "--only" => only = only_texts(&value()?),
            other if !other.starts_with("--") && game.is_none() => game = Some(other.to_string()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let game = game.ok_or_else(|| USAGE.to_string())?;
    let root = scan::game_root(Path::new(&game)).ok_or_else(|| format!("no game files (sys/main.dol and files/) in {game}"))?;
    if watch_stdin {
        sb4_hd::manage::exit_when_stdin_closes("the program that started the build has ended");
    }
    let game_id = scan::game_id(&root);
    let find = |id: &str| models::find(id).ok_or_else(|| format!("unknown model {id}; `sb4-hd-pack models` lists them"));
    let set = models::Set { surface: find(&model_id)?, drawn: find(&drawn_id)?, alpha: find(&alpha_id)?, agreeing: find(&agreeing_id)? };
    let pack_dir = Path::new(&pack_dir);
    // One build at a time in a pack folder (it also covers the model downloads, which are
    // written to files of their own name): the lock is let go when this function ends.
    let _lock = pack::lock(pack_dir)?;
    // A new pack finished by an earlier build, or cut off in being put in place, is put in place first.
    // (A pack that has to wait is an error: the build and the update say the pack is not finished.)
    if let Some(waiting) = pack::settle(pack_dir)? {
        return Err(waiting);
    }
    let (mut found, unread) = scan::scan_and_count(&root);
    let all = found.len();
    // (A build of some of the textures, a development aid, leaves the maps alone.)
    let whole = only.is_empty() && limit >= all;
    keep_only(&mut found, &only);
    found.truncate(limit);
    // (Nor is a pack told whole for a version some of whose files could not be read.)
    let version = pack::For { game_id: game_id.as_deref(), whole: found.len() == all && unread == 0 };
    // Up to date: finished for these models with every texture there, each made the way the
    // review's list says.
    if let Some(m) = sb4_hd::read_manifest(pack_dir).filter(|_| !again) {
        let stamp = std::fs::read_to_string(pack_dir.join("build.txt")).unwrap_or_default();
        if m.model == set.label()
            && stamp == pack::stamp(&set)
            // no build that added to it was cut off
            && !pack::being_added_to(pack_dir)
            && found.iter().all(|f| pack::done(pack_dir, f.key) || !needs_file(f))
            // and nothing made another way than the review's list asks now
            && pack::changed(&found, pack_dir, &pack::asked(&found, &reviewed::action)).is_empty()
        {
            // (A pack that has every texture of these files is made for their version, whoever made it.)
            pack::record_version(pack_dir, version)?;
            eprintln!("[hd-pack] the HD texture pack is up to date ({} textures, {})", m.textures, m.model);
            // (Its maps may not be: made by an earlier builder that had none, or another way.)
            if whole {
                maps_or_say(&found, pack_dir);
            }
            let _ = std::fs::remove_file(sb4_hd::manage::progress_file(pack_dir));
            return Ok(());
        }
    }
    let loading = Instant::now();
    let device = gpu();
    let load = |m: &models::Model| -> Result<nets::Net, String> {
        let weights = models::ensure(m, Path::new(&models_dir))?;
        let started = Instant::now();
        let w = weights::Weights::load(&weights)?;
        let (net, precision) = if full_precision { (nets::Net::load(&w, &device)?, nets::Precision::Full) } else { nets::Net::load_fast(&w, &device)? };
        eprintln!("{}: {} {}x, {precision:?} precision, {:.0} s", weights.display(), net.kind(), net.scale(), started.elapsed().as_secs_f64());
        Ok(net)
    };
    let (net, drawn_net, alpha_net, agreeing_net) = (load(set.surface)?, load(set.drawn)?, load(set.alpha)?, load(set.agreeing)?);
    eprintln!("[hd-pack] models ready in {:.0} s", loading.elapsed().as_secs_f64());
    if [&drawn_net, &alpha_net, &agreeing_net].iter().any(|other| other.scale() != net.scale()) || net.scale() != sb4_hd::SCALE as usize {
        return Err(format!("{} does not upscale every texture {} times", set.label(), sb4_hd::SCALE));
    }
    // (The same model given twice is one network.)
    let agreeing = if set.agreeing.id == set.drawn.id || set.agreeing.id == set.surface.id { Vec::new() } else { vec![&agreeing_net] };
    // (Smaller where an earlier try lost the graphics device: see `supervise`.)
    let tile = std::env::var(TILE).ok().and_then(|v| v.parse().ok()).filter(|t| (32..=1024).contains(t)).unwrap_or(256);
    let up = upscale::Upscaler { net: &net, drawn_net: &drawn_net, alpha_net: &alpha_net, device: &device, pad: 16, tile, treatment: upscale::TREATMENT, agreeing };
    let started = Instant::now();
    // A pack built another way than the finished one is made beside it (`<pack>.next`), which
    // stays in use until the new one is done.
    // (With `--again` a finished pack is not added to but made anew beside itself, the new one
    // gone on with where an earlier `--again` stopped.)
    let work = if again && sb4_hd::is_complete(pack_dir) { sb4_hd::sibling(pack_dir, "next") } else { pack::place(pack_dir, &pack::stamp(&set)) };
    if work != pack_dir {
        eprintln!("[hd-pack] building the new pack in {}; {} stays in use until it is finished", work.display(), pack_dir.display());
    }
    let summary = pack::build(&found, &up, &work, &set, version)?;
    eprintln!(
        "[hd-pack] done in {:.0} s: {} textures made again because the review's list changed for them; \
         {} copies made ({} of them gentle, {} smooth; {} made again to be like the rest of their group), \
         {} copies for painted mip levels, {} kept from before, {} textures of one colour, \
         {} left as they are (their copy would show nothing new, or the game reads them as numbers)",
        started.elapsed().as_secs_f64(),
        summary.changed,
        summary.written,
        summary.gentle,
        summary.smooth,
        summary.alike,
        summary.painted,
        summary.kept,
        summary.skipped,
        summary.left
    );
    if work != pack_dir {
        match pack::settle(pack_dir)? {
            Some(waiting) => return Err(waiting),
            None => eprintln!("[hd-pack] the new pack is in place in {}", pack_dir.display()),
        }
    }
    // What each texture's surface is made of, for the path tracer, from the copies now in place
    // (before the note of how far the build is goes: the launcher takes the pack for finished
    // when that is gone).
    if whole {
        maps_or_say(&found, pack_dir);
    }
    let _ = std::fs::remove_file(sb4_hd::manage::progress_file(pack_dir));
    Ok(())
}

/// [`make_maps`] after a build: the pack is finished and in place by then, so maps that cannot
/// be made (no room left on the drive, say) are said and are no failed pack. The next build,
/// or `sb4-hd-pack maps`, makes what is missing.
fn maps_or_say(found: &[scan::Found], pack_dir: &Path) {
    if let Err(e) = make_maps(found, pack_dir) {
        eprintln!("[hd-pack] the pack is in place, but the maps of its surfaces for the path tracer were not all made: {e}. `sb4-hd-pack maps` makes them");
    }
}

/// Makes the maps of the surfaces' materials in `pack_dir` (see [`maps`]) for the textures
/// `found`, those that are not there yet or whose colour copy has changed, and says what it made.
fn make_maps(found: &[scan::Found], pack_dir: &Path) -> Result<(), String> {
    let started = Instant::now();
    let summary = maps::build(found, pack_dir)?;
    eprintln!(
        "[hd-pack] maps done in {:.0} s: of {} textures, {} have a normal map and {} a material map ({} kept from before), \
         {} are plain surfaces by their numbers alone, {} are a reflection's or a highlight's picture, {} give light of their own",
        started.elapsed().as_secs_f64(),
        summary.textures,
        summary.normals,
        summary.materials,
        summary.kept,
        summary.plain,
        summary.reflections,
        summary.glowing
    );
    Ok(())
}

/// `maps`: what each texture's surface is made of, for the path tracer (see [`maps`]), made from
/// the pack's finished copies. No network, no download.
fn maps_command(args: &[String]) -> Result<(), String> {
    let mut game = None;
    let mut pack_dir = "hd/pack".to_string();
    let mut limit = usize::MAX;
    let mut only: Vec<String> = Vec::new();
    let mut sheets = None;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--pack" => pack_dir = value()?,
            "--limit" => limit = value()?.parse().map_err(|_| "bad --limit")?,
            "--only" => only = only_texts(&value()?),
            "--sheets" => sheets = Some(value()?),
            other if !other.starts_with("--") && game.is_none() => game = Some(other.to_string()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let game = game.ok_or_else(|| USAGE.to_string())?;
    let root = scan::game_root(Path::new(&game)).ok_or_else(|| format!("no game files (sys/main.dol and files/) in {game}"))?;
    let pack_dir = Path::new(&pack_dir);
    // (Not beside a build of the colour copies, which the maps are made from; and a new pack
    // such a build finished is put in place first, as `build` does.)
    let _lock = pack::lock(pack_dir)?;
    if let Some(waiting) = pack::settle(pack_dir)? {
        return Err(waiting);
    }
    let mut found = scan::scan(&root);
    keep_only(&mut found, &only);
    found.truncate(limit);
    if let Some(out) = sheets {
        let written = maps::sheets(&found, pack_dir, Path::new(&out))?;
        eprintln!("[hd-pack] {written} sheets in {out}: colour, normals, roughness/metallic/hollows, light");
        return Ok(());
    }
    make_maps(&found, pack_dir)
}

/// Whether a texture gets a file in the pack or a marker that it is left as it is (the rest
/// are of one colour).
fn needs_file(f: &scan::Found) -> bool {
    pack::worth_upscaling(&f.texture, &upscale::decode_level(&f.texture, 0))
}

/// `missing`: how many textures of the game's files the pack in `--pack` (default `hd/pack`) has
/// no copy for and no note that it is left as it is, not counting those of one colour, which are
/// left as they are. These are what a build from these files makes.
fn missing(args: &[String]) -> Result<(), String> {
    let mut game = None;
    let mut pack_dir = "hd/pack".to_string();
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--pack" => pack_dir = it.next().cloned().ok_or("--pack needs a value")?,
            other if !other.starts_with("--") && game.is_none() => game = Some(other.to_string()),
            other => return Err(format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    let game = game.ok_or_else(|| USAGE.to_string())?;
    let root = scan::game_root(Path::new(&game)).ok_or_else(|| format!("no game files (sys/main.dol and files/) in {game}"))?;
    // (The launcher keeps the answer, so one that is not of all the files is not given.)
    let (found, unread) = scan::scan_and_count(&root);
    if unread > 0 {
        return Err(format!("{unread} of the game's files and folders could not be read"));
    }
    let (count, texels) = pack::lacking(&found, Path::new(&pack_dir), &|f| needs_file(f));
    println!("missing {count} of {} textures, {:.2} M texels, {}", found.len(), texels as f64 / 1e6, scan::game_id(&root).unwrap_or_else(|| "unknown".to_string()));
    Ok(())
}

#[cfg(test)]
mod supervise_tests {
    use super::*;

    #[test]
    fn a_lost_device_is_known_by_what_the_build_said() {
        let said = r#"f32 output: StorageAccess(Read("The device is poisoned\nCaused by:\nUnknown: Device is lost\nBacktrace:\nNo backtrace available"))"#;
        assert!(device_lost(said));
        assert!(device_lost("Vulkan: The logical device has been lost"));
        assert!(device_lost("error: ... ERROR_DEVICE_LOST ..."));
        assert!(!device_lost("[hd-pack] 12/3300 textures, 1.0/900.0 M texels, 1 min so far, about 2 h left"));
        assert!(!device_lost("error: no game files (sys/main.dol and files/) in x"));
    }

    #[test]
    fn a_card_without_memory_left_is_known_by_what_the_build_said() {
        assert!(out_of_memory("called `Result::unwrap()` on an `Err` value: out of device memory allocating 268435456 bytes"));
        assert!(out_of_memory("wgpu error: Out of Memory"));
        assert!(!out_of_memory("[hd-pack] 12/3300 textures, 1.0/900.0 M texels, 1 min so far, about 2 h left"));
        assert!(!out_of_memory("error: No space left on device"));
    }

    #[test]
    fn the_textures_done_are_read_from_the_builds_lines() {
        assert_eq!(textures_done("[hd-pack] 120/3300 textures, 1.0/900.0 M texels, 1 min so far, about 2 h left"), Some(120));
        assert_eq!(textures_done("[hd-pack] models ready in 3 s"), None);
        assert_eq!(textures_done("[hd-pack] 1/2 things"), None);
        assert_eq!(textures_done("120/3300 textures"), None);
    }

    #[test]
    fn a_lost_device_is_tried_again_smaller_and_then_while_more_is_made() {
        // Each smaller way in turn, whatever was made.
        assert_eq!(next_try(0, 0, None, None, false), Some((1, 0)));
        assert_eq!(next_try(1, 0, Some(10), Some(10), false), Some((2, 0)));
        let last = WAYS.len() - 1;
        // The last way again while each try gets further, up to MORE_TRIES times.
        assert_eq!(next_try(last, 0, Some(10), Some(40), false), Some((last, 1)));
        assert_eq!(next_try(last, 1, Some(40), Some(40), false), None);
        assert_eq!(next_try(last, 1, Some(40), None, false), None);
        assert_eq!(next_try(last, 0, Some(40), Some(40), true), Some((last, 1)));
        assert_eq!(next_try(last, 1, Some(40), Some(40), true), None);
        assert_eq!(next_try(last, 1, Some(40), Some(41), true), Some((last, 2)));
        assert_eq!(next_try(last, 0, None, Some(0), false), None);
        assert_eq!(next_try(last, MORE_TRIES, Some(40), Some(50), true), None);
    }

    #[test]
    fn a_tile_override_can_skip_known_bad_dispatch_sizes() {
        assert_eq!(first_way(256), 0);
        assert_eq!(first_way(128), 1);
        assert_eq!(first_way(96), 2);
        assert_eq!(first_way(32), 2);
    }

    #[test]
    fn each_way_is_smaller_than_the_one_before() {
        for pair in WAYS.windows(2) {
            assert!(pair[1].0 < pair[0].0 && pair[1].1 > pair[0].1, "{pair:?}");
        }
        // The smallest tile still has room inside the networks' smallest input with its border.
        assert!(WAYS.iter().all(|w| w.0 >= 32));
    }
}
