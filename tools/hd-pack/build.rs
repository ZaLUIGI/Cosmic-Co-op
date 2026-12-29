//! Links the C++ runtime on Linux after everything else.
//!
//! `intel_tex_2` (the BC7 texture compressor) links a prebuilt static library of its own, which
//! is C++: it needs the C++ runtime (`__gxx_personality_v0` and others), and its build script
//! does not link one. `src/main.rs` asks for it with `#[link(name = "stdc++")]`, but rustc puts a
//! program's own libraries before its crates', so a linker that drops a library nothing needs
//! yet (GNU ld's and gold's `--as-needed`, which many distributions turn on) can leave it out
//! before the compressor asks for it. Given here, it comes at the end of the link line (as
//! `RUSTFLAGS="-C link-arg=-lstdc++"` would put it), after everything that needs it.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux") {
        println!("cargo:rustc-link-arg=-lstdc++");
    }
}
