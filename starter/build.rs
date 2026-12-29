//! Gives the starter the launcher's icon on Windows.

#[path = "../launcher/icon_resource.rs"]
mod icon_resource;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../launcher/icon_resource.rs");
    icon_resource::embed(std::path::Path::new("../launcher/icon.ico"));
}
