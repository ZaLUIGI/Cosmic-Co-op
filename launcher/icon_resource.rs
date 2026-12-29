//! Puts an icon file into the program being built, as its resource 1: Explorer and the taskbar
//! show it, and a window can take it from the program. Shared by the launcher's build script
//! and the game's (`game/app/build.rs`). Their icons are made from the player's game files, so
//! they are not in the repository: `sb4-launcher --write-icon` writes the launcher's (the
//! Starship Mario, `launcher/icon.ico`) and `--write-game-icon` the game's (its save file's
//! icon, `game/app/icon.ico`).

use std::path::{Path, PathBuf};

fn u16s(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// One entry of a compiled resource file: a header, then the data padded to four bytes.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(0x20u32.to_le_bytes());
    out.extend(u16s(&[0xFFFF, kind, 0xFFFF, id]));
    out.extend(0u32.to_le_bytes());
    out.extend(u16s(&[flags, 0x0409]));
    out.extend([0u8; 8]);
    out.extend(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// An icon file as a compiled resource file the linker takes as it is: each picture as an icon
/// resource, and the group that lists them.
fn icon_resources(ico: &[u8]) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?) as usize);
    if word(0)? != 0 || word(2)? != 1 {
        return None;
    }
    let count = word(4)? as usize;
    let mut out = Vec::new();
    // Every resource file starts with an empty entry.
    resource(&mut out, 0, 0, 0, &[]);
    let mut group = u16s(&[0, 1, count as u16]);
    for i in 0..count {
        let entry = 6 + i * 16;
        let (size, offset) = (long(entry + 8)?, long(entry + 12)?);
        let id = i as u16 + 1;
        resource(&mut out, 3, id, 0x1010, ico.get(offset..offset + size)?);
        group.extend(ico.get(entry..entry + 12)?);
        group.extend(id.to_le_bytes());
    }
    resource(&mut out, 14, 1, 0x1030, &group);
    Some(out)
}

/// Links the icon file `ico` (relative to the package being built) into the package's
/// programs. Without the file, or without Windows' own linker, they get no icon and the build
/// goes on.
pub fn embed(ico: &Path) {
    if ico.is_file() {
        println!("cargo:rerun-if-changed={}", ico.display());
    } else {
        // Cargo runs the script on every build while a file it watches is missing; the folder
        // shows the icon when it is written.
        let folder = ico.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        println!("cargo:rerun-if-changed={}", folder.display());
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Ok(bytes) = std::fs::read(ico) else {
        return;
    };
    let Some(resources) = icon_resources(&bytes) else {
        println!("cargo:warning={} is not an icon file; the program gets no icon", ico.display());
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&out, resources).expect("write the icon resource");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
