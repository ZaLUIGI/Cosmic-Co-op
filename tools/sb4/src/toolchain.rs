//! A C toolchain of FaceShip's own, for a Linux where there is none that works.
//!
//! Building FaceShip compiles some C (the disc image readers' bzip2 and lzma, the TLS library's
//! assembly) and links every program with the system's `cc`. A Steam Deck has none: SteamOS is
//! read-only, ships no compiler, no system headers and no development files of the C library,
//! asks for a password nobody set, and loses what pacman puts in at the next update. So setup
//! downloads Zig (its official release from ziglang.org: clang, lld, and the headers and linking
//! stubs of every glibc version in one folder) into `toolchain/` beside the source, which needs
//! no administrator rights and touches nothing of the system, and cargo is told to use it.
//!
//! Zig is not a drop-in `cc`, as `cargo-zigbuild` found: rustc passes `-lgcc_s`, which Zig has no
//! library of (its unwinder is `-lunwind`), and a target that Zig must be told (`-target`, with
//! the glibc version to link against, so that nothing of the system's C library is looked for).
//! Each tool cargo is pointed at is therefore a small script that runs this program as
//! `sb4 zig-wrap <zig> <tool> <arguments>`, which fixes the arguments (response files too, which
//! rustc uses for a long link line) and runs Zig. Cargo is pointed at them by
//! `<checkout>/.cargo/config.toml`, so that everything cargo builds under the folder uses them
//! with nothing set by hand: the launcher, the game, the HD pack builder, and the launcher's own
//! updates later. The block is FaceShip's and removable (see [`CONFIG_BEGIN`]).
//!
//! Which program is a C compiler is decided by using it: a tiny program is compiled and linked
//! ([`system_cc_works`]), since SteamOS may have a `cc` that cannot link anything.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::archive;
use crate::build::command;
use std::path::{Path, PathBuf};

/// The Zig release FaceShip builds with: 0.15.2, whose `zig cc` builds Rust's own C dependencies
/// (the same pairing `cargo-zigbuild` is tested with). The files and their SHA-256 are those
/// ziglang.org's own `download/index.json` lists for it.
pub const ZIG_VERSION: &str = "0.15.2";

/// The glibc the programs are linked against: 2.17 is the oldest Rust's standard library runs on, so
/// that the programs run on any glibc newer than that (all the system's own is newer).
pub const GLIBC: &str = "2.17";

/// A Zig release file.
pub struct Pin {
    pub arch: &'static str,
    pub sha256: &'static str,
    /// The size of the download, as ziglang.org lists it.
    pub bytes: u64,
}

pub const PINS: &[Pin] = &[
    Pin { arch: "x86_64", sha256: "02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239", bytes: 53_733_924 },
    Pin { arch: "aarch64", sha256: "958ed7d1e00d0ea76590d27666efbf7a932281b3d7ba0c6b01b0ff26498f667f", bytes: 49_471_996 },
];

/// What the toolchain takes on the drive once unpacked, with a margin: in gigabytes.
pub const DISK_GB: f64 = 0.5;

/// What the download is, in megabytes, as setup says it before Install is pressed.
pub fn download_mb() -> u64 {
    pin().map_or(54, |pin| (pin.bytes + 500_000) / 1_000_000)
}

/// The pin for this system's processor.
pub fn pin() -> Option<&'static Pin> {
    PINS.iter().find(|pin| pin.arch == std::env::consts::ARCH)
}

pub fn url(pin: &Pin) -> String {
    format!("https://ziglang.org/download/{ZIG_VERSION}/zig-{}-linux-{ZIG_VERSION}.tar.xz", pin.arch)
}

/// Rust's name for the system's processor and library, which cargo's settings are named by.
pub fn host_triple() -> String {
    format!("{}-unknown-linux-gnu", std::env::consts::ARCH)
}

/// Zig's name for what is built: the processor, Linux, and the glibc to link against.
fn zig_target() -> String {
    format!("{}-linux-gnu.{GLIBC}", std::env::consts::ARCH)
}

/// The tools cargo is pointed at, each a script by this name.
const KINDS: [&str; 4] = ["cc", "c++", "ar", "ranlib"];

/// Where the toolchain is: everything in one folder, which removing leaves nothing of.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub dir: PathBuf,
}

impl Layout {
    pub fn in_checkout(root: &Path) -> Layout {
        Layout { dir: root.join("toolchain") }
    }

    pub fn zig_dir(&self) -> PathBuf {
        self.dir.join(format!("zig-{ZIG_VERSION}"))
    }

    pub fn zig(&self) -> PathBuf {
        self.zig_dir().join("zig")
    }

    pub fn bin(&self) -> PathBuf {
        self.dir.join("bin")
    }

    /// This program's copy that the scripts run (`zig-wrap`).
    pub fn tool(&self) -> PathBuf {
        self.bin().join("faceship-toolchain")
    }

    pub fn script(&self, kind: &str) -> PathBuf {
        self.bin().join(format!("faceship-{}", kind.replace('+', "p")))
    }

    pub fn cache(&self) -> PathBuf {
        self.dir.join("cache")
    }
}

// ---------------------------------------------------------------------------------------------
// The wrappers
// ---------------------------------------------------------------------------------------------

/// `text` as one word of a POSIX shell: in single quotes, so that spaces, brackets and every
/// other character of a folder's name are what they are.
pub fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The script cargo runs for one tool.
pub fn script_text(layout: &Layout, kind: &str) -> String {
    format!(
        "#!/bin/sh\n# Written by FaceShip's setup: the C toolchain it downloaded (Zig), made to take rustc's and cc's arguments.\nexec {} zig-wrap {} {} \"$@\"\n",
        sh_quote(&layout.tool().to_string_lossy()),
        sh_quote(&layout.zig().to_string_lossy()),
        sh_quote(kind)
    )
}

/// What follows an argument that Zig is to be given as it is, or not at all.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Next {
    #[default]
    Filter,
    Keep,
    Skip,
}

/// The arguments for Zig from those a compiler or linker was called with. What it changes is what
/// `cargo-zigbuild` found Zig 0.15 refuses or misreads of what rustc 1.99 and later, and the `cc`
/// crate, pass: Zig has no libgcc_s (its unwinder is libunwind); the target is given once, by the
/// wrapper; some linker options are unknown to Zig's linker driver and would stop the link as
/// "unsupported linker arg" (`--no-undefined-version`, which rustc passes with the version script
/// of every proc macro, is one); and CPU names are spelled with underscores (`x86-64-v3` is
/// `x86_64_v3`). Whatever is not named here is passed on as it is.
pub struct Mender {
    arch: String,
    next: Next,
}

impl Mender {
    pub fn new(arch: &str) -> Mender {
        Mender { arch: arch.to_string(), next: Next::Filter }
    }

    /// The arguments Zig gets for one: none, the same, or others.
    pub fn arg(&mut self, arg: &str) -> Vec<String> {
        match std::mem::take(&mut self.next) {
            Next::Keep => return vec![arg.to_string()],
            Next::Skip => return Vec::new(),
            Next::Filter => {}
        }
        if arg.starts_with("-Xarch_") {
            // clang reads what follows itself: its CPU names are not Zig's.
            self.next = Next::Keep;
            return vec![arg.to_string()];
        }
        if arg == "-target" || arg == "-Wl,--dynamic-list" || arg == "-Wl,-exported_symbols_list" {
            // The target is the wrapper's. Zig 0.15 does not take the other two, with the file as
            // the next argument.
            self.next = Next::Skip;
            return Vec::new();
        }
        match arg {
            "-lgcc_s" | "-lgcc_eh" => return vec!["-lunwind".to_string()],
            // The compiler's runtime is built in.
            "-lgcc" => return Vec::new(),
            // Zig 0.12 and later ignore rustc's optimisation level for the linker, with a warning.
            "-Wl,-O1" => return Vec::new(),
            "-Wl,--no-undefined-version" | "-Wl,-znostart-stop-gc" | "-Wl,--fix-cortex-a53-843419" | "-mfix-cortex-a53-843419" | "-Wl,--no-rosegment" => return Vec::new(),
            _ => {}
        }
        if arg.starts_with("--target=") || arg.starts_with("-Wl,-plugin-opt") || arg.starts_with("-Wl,--dynamic-list,") || arg.starts_with("-Wl,-exported_symbols_list,") {
            return Vec::new();
        }
        if let Some(symbol) = arg.strip_prefix("-Wl,--undefined=") {
            return vec![format!("-Wl,-u,{symbol}")];
        }
        // Zig takes only -Wp,-MD, -Wp,-MMD and -Wp,-MT.
        if arg.starts_with("-Wp,") && !["-Wp,-MD", "-Wp,-MMD", "-Wp,-MT"].iter().any(|ok| arg.starts_with(ok)) {
            return Vec::new();
        }
        // An input file that reached the linker through `-Wl,` (a library bundled whole, as
        // `-Wl,--whole-archive -Wl,<path> -Wl,--no-whole-archive`): Zig matches every such value
        // against the options it knows, so the file goes in as a plain input.
        if let Some(path) = arg.strip_prefix("-Wl,").filter(|path| !path.starts_with('-') && !path.contains(',') && Path::new(path).is_file()) {
            return vec![path.to_string()];
        }
        if let Some(value) = arg.strip_prefix("-march=") {
            return self.cpu("-march", value);
        }
        for flag in ["-mcpu", "-mtune"] {
            if let Some(value) = arg.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')) {
                return self.cpu(flag, value);
            }
        }
        vec![arg.to_string()]
    }

    /// `-march=`, `-mcpu=` and `-mtune=` with a CPU or an architecture name.
    fn cpu(&self, flag: &str, value: &str) -> Vec<String> {
        let (name, features) = value.split_once('+').map_or((value, String::new()), |(name, rest)| (name, format!("+{rest}")));
        if self.arch == "aarch64" && flag == "-march" && name.starts_with("armv") {
            // An architecture of GCC's naming is Zig's generic CPU with the extensions named.
            let mut out = vec![format!("-mcpu=generic{}", aarch64_features(&features))];
            if features.split('+').any(|ext| ext == "crypto") {
                out.extend(["-Xassembler".to_string(), format!("-march={value}")]);
            }
            return out;
        }
        let features = if self.arch == "aarch64" { aarch64_features(&features) } else { features };
        vec![format!("{flag}={}{features}", name.replace('-', "_"))]
    }

    /// The same for a whole list.
    #[cfg(test)]
    pub fn args<'a>(&mut self, args: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        args.into_iter().flat_map(|arg| self.arg(arg)).collect()
    }
}

/// aarch64 extensions as Zig's `-mcpu` spells them: `+noX` is `-X`, and a few have another name.
fn aarch64_features(features: &str) -> String {
    let mut out = String::new();
    for ext in features.split('+').filter(|ext| !ext.is_empty() && *ext != "none") {
        let (sign, name) = match ext.strip_prefix("no") {
            Some(name) if !name.is_empty() => ('-', name),
            _ => ('+', ext),
        };
        let name = match name {
            "fp" => "fp_armv8",
            "fp16" => "fullfp16",
            "simd" => "neon",
            "profile" => "spe",
            "rng" => "rand",
            "memtag" => "mte",
            "jscvt" => "jsconv",
            "fcma" => "complxnum",
            other => other,
        };
        out.push(sign);
        out.push_str(&name.replace('-', "_"));
    }
    out
}

/// The arguments for Zig from those a compiler or linker was called with.
#[cfg(test)]
pub fn mend_args(args: &[String]) -> Vec<String> {
    Mender::new(std::env::consts::ARCH).args(args.iter().map(String::as_str))
}

/// A line of rustc's response file for the linker as the argument it holds: rustc writes one
/// argument to a line, with each backslash and each space escaped by a backslash.
pub fn unescape_response_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            out.push(chars.next().unwrap_or(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// One argument as a line of a response file that Zig reads: it takes them by the rules of a
/// Windows command line (spaces and double quotes group, a backslash counts before a quote only).
/// A single quote cannot be kept whatever is done, as Zig takes it for a quote too.
pub fn quote_response_arg(arg: &str) -> String {
    if !(arg.is_empty() || arg.starts_with('#') || arg.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'')) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(2 * slashes + 1));
                slashes = 0;
                out.push('"');
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                slashes = 0;
                out.push(c);
            }
        }
    }
    out.push_str(&"\\".repeat(2 * slashes));
    out.push('"');
    out
}

/// The text of rustc's response file for the linker (`@file`, which rustc uses when a link line is
/// too long for the system) as Zig is to read it: each argument unescaped, mended, and quoted
/// again. The state of `mender` goes on from the command line into the file.
pub fn mend_response(text: &str, mender: &mut Mender) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        for arg in mender.arg(&unescape_response_line(line)) {
            out.push_str(&quote_response_arg(&arg));
            out.push('\n');
        }
    }
    out
}

/// What Zig is run with before the arguments of the call it stands in for (`args`, as they were
/// given).
pub fn zig_prefix(kind: &str, args: &[String]) -> Vec<String> {
    let mut out = vec![kind.to_string()];
    if matches!(kind, "cc" | "c++") {
        out.extend(["-target".to_string(), zig_target()]);
        // Zig turns the undefined-behaviour checks on at no optimisation, which the C of the
        // crates built here (zlib's, bzip2's, the TLS library's) is not written to pass.
        out.push("-fno-sanitize=undefined".to_string());
        // A program is linked without its symbols unless Zig is told to keep them, and the
        // panic backtraces and crash reports of the launcher and the game name functions by them.
        if !args.iter().any(|arg| matches!(arg.as_str(), "-c" | "-E" | "-S" | "-M" | "-MM")) {
            out.push("-g".to_string());
        }
    }
    out
}

/// The command a wrapped tool runs: Zig's own program and the arguments it gets.
#[cfg(test)]
pub fn zig_args(kind: &str, args: &[String]) -> Vec<String> {
    let mut out = zig_prefix(kind, args);
    out.extend(mend_args(args));
    out
}

/// `sb4 zig-wrap <zig> <tool> <arguments>`: what the scripts run. Returns the exit code.
pub fn wrap(args: &[String]) -> i32 {
    let (Some(zig), Some(kind)) = (args.first(), args.get(1)) else {
        eprintln!("faceship toolchain: usage: zig-wrap <zig> <cc|c++|ar|ranlib> <arguments>");
        return 2;
    };
    let zig = PathBuf::from(zig);
    let layout = Layout { dir: zig.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default() };
    let mut mender = Mender::new(std::env::consts::ARCH);
    let mut mended = Vec::new();
    let mut made = Vec::new();
    for arg in &args[2..] {
        // rustc's response file for a long link line is rewritten as Zig reads such files.
        let rewritten = arg.strip_prefix('@').filter(|file| file.ends_with("linker-arguments")).and_then(|file| {
            let text = std::fs::read_to_string(file).ok()?;
            let path = layout.cache().join(format!("response-{}-{}.txt", std::process::id(), made.len()));
            std::fs::create_dir_all(layout.cache()).ok()?;
            std::fs::write(&path, mend_response(&text, &mut mender)).ok()?;
            made.push(path.clone());
            Some(format!("@{}", path.display()))
        });
        match rewritten {
            Some(file) => mended.push(file),
            None => mended.extend(mender.arg(arg)),
        }
    }
    let cache = layout.cache();
    let status = std::process::Command::new(&zig)
        .args(zig_prefix(kind, &args[2..]))
        .args(&mended)
        .env("ZIG_GLOBAL_CACHE_DIR", &cache)
        .env("ZIG_LOCAL_CACHE_DIR", &cache)
        .status();
    for path in made {
        let _ = std::fs::remove_file(path);
    }
    match status {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("faceship toolchain: Zig ({}) could not be started: {e}", zig.display());
            127
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Cargo's settings
// ---------------------------------------------------------------------------------------------

/// The first and last line of the block this program owns in the checkout's cargo settings.
pub const CONFIG_BEGIN: &str = "# >>> faceship toolchain: written by FaceShip's setup; delete these lines to build with the system's compiler";
pub const CONFIG_END: &str = "# <<< faceship toolchain";
/// How the block's first line starts, which is what it is found by: the words after it are for a
/// person and have changed (a trial build of 1.0.1 wrote the name with a small s), and `sb4.sh`
/// looks for the same start.
const CONFIG_MARK: &str = "# >>> faceship toolchain";

/// Where the block starts in `text`: at a line that starts with the mark (as `sb4.sh` looks for
/// it), not at the mark anywhere, which a comment of the player's own could quote.
fn block_start(text: &str) -> Option<usize> {
    text.match_indices(CONFIG_MARK).map(|(at, _)| at).find(|at| *at == 0 || text.as_bytes()[at - 1] == b'\n')
}

/// A string as TOML writes it.
fn toml_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The block of cargo settings that points cargo, its build scripts and the `cc` crate at the
/// toolchain.
pub fn config_block(layout: &Layout, triple: &str) -> String {
    let path = |kind: &str| toml_string(&layout.script(kind).to_string_lossy());
    let env = triple.replace('-', "_");
    format!(
        "{CONFIG_BEGIN}\n[target.{triple}]\nlinker = {cc}\n\n[env.CC_{env}]\nvalue = {cc}\n\n[env.CXX_{env}]\nvalue = {cxx}\n\n[env.AR_{env}]\nvalue = {ar}\n\n[env.RANLIB_{env}]\nvalue = {ranlib}\n\n# The TLS library builds with the C compiler, and needs no CMake.\n[env.AWS_LC_SYS_CMAKE_BUILDER]\nvalue = \"0\"\n{CONFIG_END}\n",
        cc = path("cc"),
        cxx = path("c++"),
        ar = path("ar"),
        ranlib = path("ranlib"),
    )
}

/// `existing` settings without FaceShip's block.
pub fn without_block(existing: &str) -> String {
    let (Some(begin), Some(end)) = (block_start(existing), existing.find(CONFIG_END)) else {
        return existing.to_string();
    };
    if end < begin {
        return existing.to_string();
    }
    let after = &existing[end + CONFIG_END.len()..];
    let mut text = existing[..begin].trim_end().to_string();
    let rest = after.trim_start_matches('\n');
    if !text.is_empty() && !rest.is_empty() {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(rest);
    text
}

/// The settings file with FaceShip's block in it (an older block replaced), or what is wrong:
/// settings of the player's own that already set the linker of this target.
pub fn merge_config(existing: Option<&str>, block: &str, triple: &str) -> Result<String, String> {
    let kept = existing.map(without_block).unwrap_or_default();
    if kept.contains(&format!("[target.{triple}]")) {
        return Err(format!(
            ".cargo/config.toml already has settings of its own for [target.{triple}]: remove them (FaceShip's toolchain sets the linker there), or set that linker to a working C compiler and run setup again"
        ));
    }
    let mut text = kept.trim_end().to_string();
    if !text.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(block);
    Ok(text)
}

fn config_path(root: &Path) -> PathBuf {
    root.join(".cargo").join("config.toml")
}

/// Whether the checkout's cargo settings point at a toolchain.
pub fn configured(root: &Path) -> bool {
    std::fs::read_to_string(config_path(root)).is_ok_and(|text| block_start(&text).is_some())
}

fn write_config(root: &Path, layout: &Layout) -> Result<(), String> {
    let path = config_path(root);
    let existing = std::fs::read_to_string(&path).ok();
    let text = merge_config(existing.as_deref(), &config_block(layout, &host_triple()), &host_triple())?;
    if existing.as_deref() == Some(text.as_str()) {
        return Ok(());
    }
    std::fs::create_dir_all(path.parent().expect("a file has a folder")).map_err(|e| sb4_kits::net::file_error(&path, &e))?;
    std::fs::write(&path, text).map_err(|e| sb4_kits::net::file_error(&path, &e))
}

/// Takes the block away: the system's compiler works (again).
fn remove_config(root: &Path) {
    let path = config_path(root);
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    if block_start(&text).is_none() {
        return;
    }
    let rest = without_block(&text);
    let _ = if rest.trim().is_empty() { std::fs::remove_file(&path) } else { std::fs::write(&path, rest) };
}

// ---------------------------------------------------------------------------------------------
// What works
// ---------------------------------------------------------------------------------------------

/// The C file that is compiled and linked to see that a compiler works: it needs the C library's
/// headers and its math library, as the dependencies' C does.
const PROBE: &str = "#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\n#include <math.h>\nint main(int argc, char **argv) {\n    char *text = malloc(16);\n    strcpy(text, \"ok\");\n    printf(\"%s %f\\n\", text, sqrt((double)argc + 3.0));\n    free(text);\n    return 0;\n}\n";

/// A folder for temporary files that programs run from: the system's own, or where that one does
/// not let them (`/tmp` mounted `noexec`) one of the player's cache folder.
pub fn temp_for_programs() -> PathBuf {
    static FOLDER: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let temp = std::env::temp_dir();
            if cfg!(windows) || allows_programs(&temp).is_ok() {
                return temp;
            }
            let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|dir| dir.is_absolute()).or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")));
            cache.map(|cache| cache.join("faceship-setup")).filter(|dir| allows_programs(dir).is_ok()).unwrap_or(temp)
        })
        .clone()
}

/// A folder for a probe, made new.
fn probe_dir(label: &str) -> Result<PathBuf, String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let dir = temp_for_programs().join(format!("faceship-probe-{label}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// The last lines a failed program printed, for what is said of it.
pub fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// What to add to "the program could not run" when a program that was linked fine does not start
/// because the system has no dynamic loader at the usual place (NixOS has none: its programs are
/// made to find their own).
fn loader_hint(error: &std::io::Error) -> String {
    let loader = if std::env::consts::ARCH == "aarch64" { "/lib/ld-linux-aarch64.so.1" } else { "/lib64/ld-linux-x86-64.so.2" };
    if cfg!(target_os = "linux") && error.kind() == std::io::ErrorKind::NotFound && !Path::new(loader).exists() {
        format!(" (this system has no {loader}, where programs made by anyone but NixOS look for the C library: on NixOS turn on `programs.nix-ld.enable = true` in its configuration, or run setup inside `steam-run` or a Distrobox container)")
    } else {
        String::new()
    }
}

/// Compiles and links the probe with `cc` (a program name or path), and runs it when it can.
fn try_cc(cc: &std::ffi::OsStr, label: &str) -> Result<(), String> {
    let dir = probe_dir(label)?;
    let result = (|| {
        let source = dir.join("probe.c");
        std::fs::write(&source, PROBE).map_err(|e| e.to_string())?;
        let out = command(cc).arg(&source).arg("-o").arg(dir.join("probe")).args(if cfg!(target_os = "linux") { vec!["-lm", "-lgcc_s"] } else { vec!["-lm"] }).output().map_err(|e| format!("{} could not be started: {e}", cc.to_string_lossy()))?;
        if !out.status.success() {
            return Err(last_lines(&String::from_utf8_lossy(&out.stderr), 6));
        }
        // Running it shows that what was linked can start (a drive that does not allow programs
        // fails here, as the build would later).
        match command(dir.join("probe")).output() {
            Ok(run) if String::from_utf8_lossy(&run.stdout).starts_with("ok") => Ok(()),
            Ok(run) => Err(format!("the test program ran but said {:?}", String::from_utf8_lossy(&run.stdout))),
            Err(e) => Err(format!("the test program was built but could not run: {e}{}", loader_hint(&e))),
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}


/// Whether the system's `cc` compiles and links a program: decided by doing it. Err says why not.
pub fn system_cc_works() -> Result<(), String> {
    try_cc(std::ffi::OsStr::new("cc"), "system")
}

/// Whether a folder lets programs run from it (a drive can be mounted so that they cannot: an SD
/// card often is), checked by running a script written there.
pub fn allows_programs(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| sb4_kits::net::file_error(dir, &e))?;
    let script = dir.join(format!(".faceship-run-test-{}", std::process::id()));
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").map_err(|e| sb4_kits::net::file_error(&script, &e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700));
    }
    let ran = std::process::Command::new(&script).status();
    let _ = std::fs::remove_file(&script);
    match ran {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("a test program in {} stopped with {status}", dir.display())),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Err(format!(
            "the drive that holds {} does not allow programs to run from it (an SD card or a drive mounted \"noexec\"), and the build runs programs it makes there. Choose a folder on the internal drive (your home folder), or mount the drive so that it allows programs, and run setup again",
            dir.display()
        )),
        Err(e) => Err(format!("a test program could not be run from {}: {e}", dir.display())),
    }
}

// ---------------------------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------------------------

/// Whether the copy of this program that the scripts run is the one that is running: a newer
/// setup program mends more of the compilers' arguments than an older one did, and the copy must
/// not stay the old one.
fn tool_is_current(layout: &Layout) -> bool {
    let Ok(exe) = std::env::current_exe() else { return true };
    match (archive::sha256_file(&layout.tool()), archive::sha256_file(&exe)) {
        (Ok(have), Ok(own)) => have == own,
        (Ok(_), Err(_)) => true,
        _ => false,
    }
}

/// Whether the files of the toolchain are all in place, and Zig runs.
fn installed(layout: &Layout) -> bool {
    let zig = layout.zig();
    zig.is_file()
        && layout.tool().is_file()
        && tool_is_current(layout)
        // (Each script as it would be written now: they name this folder's files by their whole
        // paths, and a folder that was moved has scripts that start what is no longer there.)
        && KINDS.iter().all(|kind| std::fs::read_to_string(layout.script(kind)).is_ok_and(|text| text == script_text(layout, kind)))
        && command(&zig).arg("version").output().is_ok_and(|out| out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == ZIG_VERSION)
}

/// Writes the scripts and this program's copy that they run.
fn write_wrappers(layout: &Layout) -> Result<(), String> {
    let bin = layout.bin();
    std::fs::create_dir_all(&bin).map_err(|e| sb4_kits::net::file_error(&bin, &e))?;
    let exe = std::env::current_exe().map_err(|e| format!("this program's own file was not found: {e}"))?;
    let tool = layout.tool();
    let part = bin.join("faceship-toolchain.part");
    std::fs::copy(&exe, &part).map_err(|e| sb4_kits::net::file_error(&tool, &e))?;
    make_executable(&part)?;
    std::fs::rename(&part, &tool).map_err(|e| sb4_kits::net::file_error(&tool, &e))?;
    for kind in KINDS {
        let script = layout.script(kind);
        std::fs::write(&script, script_text(layout, kind)).map_err(|e| sb4_kits::net::file_error(&script, &e))?;
        make_executable(&script)?;
    }
    Ok(())
}

fn make_executable(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let _ = path;
    Ok(())
}

/// Downloads Zig into the layout, checked against its pin, and unpacks it.
fn fetch_zig(layout: &Layout) -> Result<(), String> {
    let pin = pin().ok_or_else(|| format!("FaceShip has no C toolchain for this processor ({}): install a C compiler with your system's packages (docs/BUILDING.md, \"Building on Linux\")", std::env::consts::ARCH))?;
    let url = url(pin);
    std::fs::create_dir_all(&layout.dir).map_err(|e| sb4_kits::net::file_error(&layout.dir, &e))?;
    let file = layout.dir.join(format!("zig-{ZIG_VERSION}.tar.xz"));
    let part = layout.dir.join(format!("zig-{ZIG_VERSION}.tar.xz.part"));
    let kept = archive::sha256_file(&file).ok().filter(|sum| sum == pin.sha256);
    if kept.is_none() {
        println!("Downloading Zig {ZIG_VERSION} (about {} MB) from {url} ...", download_mb());
        let _ = std::fs::remove_file(&part);
        sb4_kits::net::download_capped(&url, &part, pin.bytes * 2)?;
        let got = archive::sha256_file(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        if got != pin.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("the download of Zig has SHA-256 {got}, and ziglang.org lists {}: it was not used. Try again; if it happens again, the file at {url} may have changed, and FaceShip needs an update", pin.sha256));
        }
        std::fs::rename(&part, &file).map_err(|e| sb4_kits::net::file_error(&file, &e))?;
    }
    println!("Unpacking Zig (about {DISK_GB} GB on the drive) ...");
    let target = layout.zig_dir();
    let partial = layout.dir.join(format!("zig-{ZIG_VERSION}.partial"));
    let _ = std::fs::remove_dir_all(&partial);
    let _ = std::fs::remove_dir_all(&target);
    let reader = std::fs::File::open(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let unpacked = archive::unpack_tar(liblzma::read::XzDecoder::new(std::io::BufReader::new(reader)), &partial, 1, &|name| !name.starts_with("doc/"));
    let unpacked = match unpacked {
        Ok(done) => done,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&partial);
            // A file that is damaged in a way its checksum did not catch is fetched again next time.
            let _ = std::fs::remove_file(&file);
            return Err(format!("Zig could not be unpacked: {e}. If the drive is full, free some space. If the folder is on an SD card or drive formatted as FAT or exFAT, which cannot hold the links and program files a build needs, choose a folder on the internal drive (your home folder). Then run setup again"));
        }
    };
    std::fs::rename(&partial, &target).map_err(|e| sb4_kits::net::file_error(&target, &e))?;
    let _ = std::fs::remove_file(&file);
    println!("Zig: {} files unpacked.", unpacked.files);
    Ok(())
}

/// What the wrapped compiler does with a program, to know the whole chain works: the same test as
/// for the system's `cc`, through the scripts cargo is pointed at.
fn probe_toolchain(layout: &Layout) -> Result<(), String> {
    try_cc(layout.script("cc").as_os_str(), "zig").map_err(|e| format!("the toolchain was installed but does not build a test program: {e}{}", wsl1_words()))
}

/// Said with that failure under WSL 1, which is Windows answering Linux's calls and not a Linux
/// kernel: Zig asks for calls it does not have, and fails on every file ("failed to check
/// cache ... Unexpected"; seen with Zig 0.15.2 on 17 December 2026).
fn wsl1_words() -> &'static str {
    // (WSL 1 names its kernel "...-Microsoft"; WSL 2's is "...-microsoft-standard-WSL2".)
    if std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|release| release.contains("Microsoft")) {
        "\nThis is WSL 1, where Zig does not run. Install the system's compiler instead (sudo apt install build-essential) and run this again, or use WSL 2."
    } else {
        ""
    }
}

/// Installs the toolchain in the checkout and points cargo at it, or says why not.
pub fn install(root: &Path) -> Result<Layout, String> {
    let layout = Layout::in_checkout(root);
    allows_programs(&layout.dir)?;
    if !installed(&layout) {
        if layout.zig().is_file() {
            println!("The toolchain's files are there; its scripts are written again.");
        } else {
            fetch_zig(&layout)?;
        }
        write_wrappers(&layout)?;
    }
    if !command(layout.zig()).arg("version").output().is_ok_and(|out| out.status.success()) {
        // Unpacked, but not runnable (a damaged unpacking, or another kind of processor): it is
        // taken away so that the next run fetches it again.
        let _ = std::fs::remove_dir_all(layout.zig_dir());
        return Err("Zig was unpacked but does not start on this system: run setup again to fetch it again; if it fails again, install a C compiler with your system's packages (docs/BUILDING.md, \"Building on Linux\")".into());
    }
    write_config(root, &layout)?;
    probe_toolchain(&layout)?;
    println!("C toolchain: Zig {ZIG_VERSION} in {}.", layout.dir.display());
    Ok(layout)
}

/// What a build needs of the C toolchain, done before it starts: nothing where the system's `cc`
/// works, else the toolchain (installed if it is not), so that no build begins that cannot link.
pub fn ensure(root: &Path) -> Result<(), String> {
    let layout = Layout::in_checkout(root);
    if configured(root) && installed(&layout) {
        // Written again where the folder was moved.
        return write_config(root, &layout);
    }
    match system_cc_works() {
        Ok(()) => {
            remove_config(root);
            Ok(())
        }
        Err(why) => {
            println!("This system has no working C compiler ({}). FaceShip's own toolchain is used.", why.lines().next().unwrap_or("none was found"));
            install(root).map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout { dir: PathBuf::from("/run/media/deck/SD1/Backups/Recomps/Super Mario Galaxy 2 (FaceShip)/FaceShip's [files]/toolchain") }
    }

    fn mended(arch: &str, args: &[&str]) -> Vec<String> {
        Mender::new(arch).args(args.iter().copied())
    }

    #[test]
    fn rustcs_arguments_are_made_ones_zig_takes() {
        let args: Vec<String> = ["-m64", "obj.o", "-Wl,--as-needed", "-lgcc_s", "-lutil", "--target=x86_64-unknown-linux-gnu", "-target", "x86_64-linux-gnu", "-lgcc", "-lc"].map(String::from).to_vec();
        assert_eq!(mend_args(&args), ["-m64", "obj.o", "-Wl,--as-needed", "-lunwind", "-lutil", "-lc"]);
        let cc = zig_args("cc", &["a.c".to_string(), "-c".to_string()]);
        assert_eq!(cc[..3], ["cc".to_string(), "-target".to_string(), format!("{}-linux-gnu.{GLIBC}", std::env::consts::ARCH)]);
        assert!(cc.contains(&"-fno-sanitize=undefined".to_string()) && cc.ends_with(&["a.c".to_string(), "-c".to_string()]));
        // Compiling does not keep symbols, linking does.
        assert!(!cc.contains(&"-g".to_string()) && zig_args("cc", &["a.o".to_string()]).contains(&"-g".to_string()));
        assert_eq!(zig_args("ar", &["cq".to_string(), "lib.a".to_string()]), ["ar", "cq", "lib.a"]);
    }

    #[test]
    fn what_rustc_1_99_passes_a_linker_on_linux_is_taken_or_mended() {
        // The link line of a proc macro and of a program as rustc passes them to the linker driver
        // of x86_64-unknown-linux-gnu (self-contained lld: -B and -fuse-ld), after cargo-zigbuild's list.
        let line = [
            "-m64", "-Wl,--version-script=/t/list", "-Wl,--no-undefined-version", "-Wl,-znostart-stop-gc", "-B/rust/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld", "-fuse-ld=lld", "-nodefaultlibs", "-Wl,--as-needed", "-Wl,-Bstatic",
            "libstd.rlib", "-Wl,-Bdynamic", "-lgcc_s", "-lutil", "-lrt", "-lpthread", "-lm", "-ldl", "-lc", "-Wl,--eh-frame-hdr", "-Wl,-z,noexecstack", "-Wl,-O1", "-Wl,--strip-debug", "-pie", "-Wl,--gc-sections", "-static-pie", "-Wl,-z,relro,-z,now",
        ];
        let got = mended("x86_64", &line);
        for gone in ["-Wl,--no-undefined-version", "-Wl,-znostart-stop-gc", "-Wl,-O1"] {
            assert!(!got.iter().any(|arg| arg == gone), "{gone} is passed to Zig");
        }
        assert!(got.contains(&"-lunwind".to_string()) && !got.contains(&"-lgcc_s".to_string()));
        // What Zig reads the same as clang is passed on untouched.
        for kept in ["-fuse-ld=lld", "-nodefaultlibs", "-Wl,--as-needed", "-Wl,-Bstatic", "-Wl,-Bdynamic", "-Wl,--eh-frame-hdr", "-Wl,-z,noexecstack", "-Wl,--strip-debug", "-pie", "-Wl,--version-script=/t/list", "-B/rust/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld"] {
            assert!(got.contains(&kept.to_string()), "{kept} is lost");
        }
        assert_eq!(got.len(), line.len() - 3);
    }

    #[test]
    fn what_the_cc_crate_passes_a_compiler_is_taken_or_mended() {
        let got = mended("x86_64", &["--target=x86_64-unknown-linux-gnu", "-m64", "-ffunction-sections", "-fdata-sections", "-fPIC", "-gdwarf-4", "-fno-omit-frame-pointer", "-march=x86-64-v3", "-mtune=x86-64", "-Wp,-U_FORTIFY_SOURCE", "-Wp,-MD,x.d", "-c", "x.S", "-o", "x.o"]);
        assert_eq!(got, ["-m64", "-ffunction-sections", "-fdata-sections", "-fPIC", "-gdwarf-4", "-fno-omit-frame-pointer", "-march=x86_64_v3", "-mtune=x86_64", "-Wp,-MD,x.d", "-c", "x.S", "-o", "x.o"]);
        assert_eq!(mended("aarch64", &["-march=armv8-a+crypto+nosimd", "-mcpu=cortex-a76+fp16"]), ["-mcpu=generic+crypto-neon", "-Xassembler", "-march=armv8-a+crypto+nosimd", "-mcpu=cortex_a76+fullfp16"]);
        assert_eq!(mended("aarch64", &["-march=armv8-a", "-mfix-cortex-a53-843419", "-Wl,--fix-cortex-a53-843419"]), ["-mcpu=generic"]);
        assert_eq!(mended("x86_64", &["-Xarch_x86_64", "-march=x86-64-v3", "-Wl,--undefined=main"]), ["-Xarch_x86_64", "-march=x86-64-v3", "-Wl,-u,main"]);
        // An option and the file that follows it, which Zig 0.15 does not take, go together.
        assert_eq!(mended("x86_64", &["-Wl,--dynamic-list", "/t/list", "-lc", "-Wl,--dynamic-list,/t/other"]), ["-lc"]);
    }

    #[test]
    fn a_file_that_reached_the_linker_through_wl_goes_in_as_an_input() {
        let dir = std::env::temp_dir().join(format!("faceship-mend-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("libwhole one.a");
        std::fs::write(&archive, b"!<arch>\n").unwrap();
        let wl = format!("-Wl,{}", archive.display());
        assert_eq!(mended("x86_64", &["-Wl,--whole-archive", &wl, "-Wl,--no-whole-archive", "-Wl,-soname,libx.so"]), ["-Wl,--whole-archive", &archive.to_string_lossy(), "-Wl,--no-whole-archive", "-Wl,-soname,libx.so"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rustcs_response_file_is_read_as_rustc_wrote_it_and_written_as_zig_reads_it() {
        // rustc escapes each space and backslash with a backslash, one argument to a line.
        assert_eq!(unescape_response_line("/run/media/deck/SD\\ 1/a\\ (b)/x.o"), "/run/media/deck/SD 1/a (b)/x.o");
        assert_eq!(unescape_response_line("a\\\\b"), "a\\b");
        // Zig reads a Windows command line's rules: quotes group, and a backslash counts before a quote.
        assert_eq!(quote_response_arg("plain.o"), "plain.o");
        assert_eq!(quote_response_arg("with space.o"), "\"with space.o\"");
        assert_eq!(quote_response_arg("a b\\"), "\"a b\\\\\"");
        assert_eq!(quote_response_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
        assert_eq!(quote_response_arg("#x"), "\"#x\"");
        let text = "-m64\n/p/SD\\ 1/a\\ (b)/x.o\n-lgcc_s\n-Wl,--no-undefined-version\n--target=x\n-lc\n";
        assert_eq!(mend_response(text, &mut Mender::new("x86_64")), "-m64\n\"/p/SD 1/a (b)/x.o\"\n-lunwind\n-lc\n");
        // An option that takes the next line is carried across from the command line.
        let mut mender = Mender::new("x86_64");
        let _ = mender.arg("-Xarch_x86_64");
        assert_eq!(mend_response("-march=x86-64-v3\n", &mut mender), "-march=x86-64-v3\n");
    }

    #[test]
    fn a_folder_with_spaces_brackets_and_quotes_in_its_name_is_one_word_in_the_script() {
        assert_eq!(sh_quote("a b (c) [d]"), "'a b (c) [d]'");
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
        let text = script_text(&layout(), "c++");
        assert!(text.starts_with("#!/bin/sh\n"));
        assert!(text.contains(&format!("exec {} zig-wrap {} 'c++'", sh_quote(&layout().tool().to_string_lossy()), sh_quote(&layout().zig().to_string_lossy()))));
        assert!(text.contains("FaceShip'\\''s [files]"));
        assert!(text.trim_end().ends_with("'c++' \"$@\""));
        assert_eq!(layout().script("c++").file_name().unwrap(), "faceship-cpp");
    }

    #[test]
    fn the_cargo_block_names_the_linker_and_the_c_tools_of_the_target() {
        let block = config_block(&layout(), "x86_64-unknown-linux-gnu");
        assert!(block.starts_with(CONFIG_BEGIN) && block.trim_end().ends_with(CONFIG_END));
        assert!(CONFIG_BEGIN.starts_with(CONFIG_MARK));
        assert!(block.contains(&format!("[target.x86_64-unknown-linux-gnu]\nlinker = {}", toml_string(&layout().script("cc").to_string_lossy()))));
        for key in ["CC_x86_64_unknown_linux_gnu", "CXX_x86_64_unknown_linux_gnu", "AR_x86_64_unknown_linux_gnu", "RANLIB_x86_64_unknown_linux_gnu"] {
            assert!(block.contains(&format!("[env.{key}]\nvalue = ")), "{key}");
        }
        assert!(block.contains("[env.AWS_LC_SYS_CMAKE_BUILDER]\nvalue = \"0\""));
        // The text is valid TOML in the parts that matter: quoted strings with backslashes escaped.
        assert_eq!(toml_string("a\\b\"c"), "\"a\\\\b\\\"c\"");
    }

    #[test]
    fn the_block_is_added_replaced_and_removed_and_the_players_own_settings_stay() {
        let triple = "x86_64-unknown-linux-gnu";
        let block = config_block(&layout(), triple);
        let first = merge_config(None, &block, triple).unwrap();
        assert_eq!(first, block);
        // Run again: the same file.
        assert_eq!(merge_config(Some(&first), &block, triple).unwrap(), first);
        let own = "[build]\njobs = 4\n";
        let mixed = merge_config(Some(own), &block, triple).unwrap();
        assert!(mixed.starts_with("[build]\njobs = 4\n\n# >>> faceship"));
        let moved = Layout { dir: PathBuf::from("/other/toolchain") };
        let again = merge_config(Some(&mixed), &config_block(&moved, triple), triple).unwrap();
        assert!(mixed.contains("FaceShip's [files]"));
        assert!(again.contains(&moved.script("cc").to_string_lossy().replace('\\', "\\\\")) && !again.contains("FaceShip's [files]") && again.starts_with("[build]\njobs = 4\n"));
        // A block whose first line has other words after its start (a trial build of 1.0.1 wrote
        // "Faceship's setup") is the same block: replaced and removed, not taken for the player's.
        let trial = mixed.replace("FaceShip's setup", "Faceship's setup");
        assert_ne!(trial, mixed);
        assert_eq!(merge_config(Some(&trial), &block, triple).unwrap(), mixed);
        assert_eq!(without_block(&trial).trim(), "[build]\njobs = 4");
        // The mark quoted in a line of the player's own is not the block's start.
        let quoting = format!("[build]\njobs = 4 {CONFIG_MARK} is what setup writes\n");
        assert_eq!(block_start(&quoting), None);
        assert_eq!(without_block(&format!("{quoting}{CONFIG_END}\n")), format!("{quoting}{CONFIG_END}\n"));
        assert_eq!(block_start(&block), Some(0));
        assert_eq!(block_start(&mixed), Some("[build]\njobs = 4\n\n".len()));
        assert_eq!(without_block(&mixed).trim(), "[build]\njobs = 4");
        assert_eq!(without_block(&first), "");
        assert_eq!(without_block("[build]\n"), "[build]\n");
        // A linker the player set for this target is not overridden silently.
        let theirs = "[target.x86_64-unknown-linux-gnu]\nlinker = \"clang\"\n";
        assert!(merge_config(Some(theirs), &block, triple).unwrap_err().contains("already has settings"));
    }

    #[test]
    fn the_pins_are_ziglang_orgs_and_the_bootstrap_script_has_the_same() {
        for pin in PINS {
            assert_eq!(pin.sha256.len(), 64);
            assert!(pin.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(url(pin).ends_with(&format!("zig-{}-linux-{ZIG_VERSION}.tar.xz", pin.arch)));
        }
        let script = include_str!("../../../sb4.sh");
        for pin in PINS {
            assert!(script.contains(pin.sha256), "sb4.sh lacks the pin for {}", pin.arch);
        }
        assert!(script.contains(&format!("ZIG_VERSION={ZIG_VERSION}")) && script.contains(&format!("GLIBC={GLIBC}")));
    }


    #[test]
    fn the_copy_the_scripts_run_is_replaced_when_it_is_not_this_program() {
        let dir = std::env::temp_dir().join(format!("faceship-tool-{}", std::process::id()));
        let layout = Layout { dir: dir.join("toolchain") };
        std::fs::create_dir_all(layout.bin()).unwrap();
        assert!(!tool_is_current(&layout), "no copy at all");
        std::fs::write(layout.tool(), b"an older sb4").unwrap();
        assert!(!tool_is_current(&layout), "another program");
        std::fs::copy(std::env::current_exe().unwrap(), layout.tool()).unwrap();
        assert!(tool_is_current(&layout));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_that_cannot_start_for_want_of_a_loader_is_told_for_nixos() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        let hint = loader_hint(&missing);
        // On a system with the loader at its usual place there is nothing to add.
        assert_eq!(hint.is_empty(), !cfg!(target_os = "linux") || Path::new(if std::env::consts::ARCH == "aarch64" { "/lib/ld-linux-aarch64.so.1" } else { "/lib64/ld-linux-x86-64.so.2" }).exists());
        assert!(loader_hint(&std::io::Error::from(std::io::ErrorKind::PermissionDenied)).is_empty());
    }
    #[test]
    fn the_last_lines_that_matter_are_kept() {
        assert_eq!(last_lines("a\n\nb\nc\nd\n", 2), "c\nd");
        assert_eq!(last_lines("", 3), "");
    }
}
