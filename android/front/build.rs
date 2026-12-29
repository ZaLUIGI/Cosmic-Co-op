//! Links libarchive (for rar mods) statically, as `android/build-libarchive.sh` builds it: the
//! Android one for the app, the host one for `cargo test`. `LIBARCHIVE_LIB_DIR` points elsewhere.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=LIBARCHIVE_LIB_DIR");
    let target = std::env::var("TARGET").unwrap_or_default();
    let which = if target.contains("android") { "android" } else { "host" };
    let dir = match std::env::var_os("LIBARCHIVE_LIB_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../libarchive/out").join(which).join("lib"),
    };
    let lib = dir.join("libarchive.a");
    if !lib.is_file() {
        panic!("{} is missing: run android/build-libarchive.sh {which}", lib.display());
    }
    println!("cargo:rerun-if-changed={}", lib.display());
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-lib=static=archive");
}
