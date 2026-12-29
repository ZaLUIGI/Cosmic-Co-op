//! The game's library for Android: which commit it was built from, as the program has it, and how
//! its file is laid out.

#[path = "../commit.rs"]
mod commit;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../commit.rs");
    commit::tell();
    // Android from 15 on may run with memory pages of 16 KB, where a library laid out for pages
    // of 4 KB does not load (NDK 28 and newer lay it out so by themselves).
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "android") {
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
    }
}
