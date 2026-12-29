//! The upscaling models the pack can be built with, where they are published, and the SHA-256 of
//! the exact file this tool was checked against. A file is downloaded once, verified, and kept
//! in the models folder; one that does not match is never used.

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

pub struct Model {
    /// Name used on the command line and stamped into the pack.
    pub id: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub about: &'static str,
}

pub const MODELS: &[Model] = &[
    Model {
        id: "pbrify-v4",
        file: "4x-PBRify_UpscalerV4.safetensors",
        url: "https://github.com/Kim2091/Kim2091-Models/releases/download/4x-PBRify_UpscalerV4/4x-PBRify_UpscalerV4.safetensors",
        sha256: "a00fa50116895a9b766aeb012edad0a14d66f3afda65539efc0f6fc28c991ba2",
        about: "4x-PBRify_UpscalerV4 by Kim2091 (DAT2, CC0) — sharp, adds material detail",
    },
    Model {
        id: "hdcube3",
        file: "4xHDcube3_500k.pth",
        url: "https://github.com/Venomalia/HDcube/releases/download/3.0/4xHDcube3_500k.pth",
        sha256: "fdffd8999df0f99d581888f78acb29e1c32f72f791691a29fcaa421319acc131",
        about: "4xHDcube3 by Venomalia (ESRGAN, trained on GameCube/Wii textures) — faithful",
    },
    Model {
        id: "hdcube4-compact",
        file: "4xHDCube4Compact.pth",
        url: "https://raw.githubusercontent.com/Venomalia/HDcube/main/v4Compact/4xHDCube4Compact.pth",
        sha256: "f841188a346581b0e851f6306b69d50da0f5ac668498bb46a32c7c1c03589e58",
        about: "4xHDCube4Compact by Venomalia (Real-ESRGAN Compact) — fast, soft",
    },
    Model {
        id: "hdcube-digital-compact",
        file: "4xHDcubeDigitalCompact.pth",
        url: "https://raw.githubusercontent.com/Venomalia/HDcube/main/v4DigitalCompact/4xHDcubeDigitalCompact.pth",
        sha256: "90f5120d084e37d761ba00bd0d861c20efc586d6d7857f3f0dc46fbbda33e3e2",
        about: "4xHDcubeDigitalCompact by Venomalia (DAT) — for PNG/JPG sources",
    },
    Model {
        id: "hdcube-digital-a",
        file: "4xHDcubeDigital-A.pth",
        url: "https://raw.githubusercontent.com/Venomalia/HDcube/main/v4Digital/4xHDcubeDigital-A.pth",
        sha256: "f3a0279812ffca9995bbce77a994231dc0144963e59b1e324b84f569e246142e",
        about: "4xHDcubeDigital-A by Venomalia (ESRGAN) — for PNG/JPG sources",
    },
    Model {
        id: "hdcube-alpha",
        file: "4xHDcube-Alpha.pth",
        url: "https://raw.githubusercontent.com/Venomalia/HDcube/main/Alpha/4xHDcube-Alpha.pth",
        sha256: "1781430c1613a037aed1f4eb7493118bff030e0fd5a2bbff641d9bf23f990d88",
        about: "4xHDcube-Alpha by Venomalia (Real-ESRGAN Compact, for GameCube/Wii alpha channels) — smooth cut-out edges",
    },
];

/// The model `sb4 build` uses for the colour of material surfaces unless told otherwise.
pub const DEFAULT: &str = "pbrify-v4";

/// The faithful model for the colour of drawn art unless told otherwise (see `upscale`).
pub const DEFAULT_DRAWN: &str = "hdcube3";

/// The model used for transparency and font glyph sheets unless told otherwise.
pub const DEFAULT_ALPHA: &str = "hdcube-alpha";

/// A second faithful model, whose agreement finer detail needs as well unless told otherwise.
pub const DEFAULT_AGREEING: &str = "hdcube-digital-a";

/// The models a pack is built with.
pub struct Set {
    pub surface: &'static Model,
    pub drawn: &'static Model,
    pub alpha: &'static Model,
    pub agreeing: &'static Model,
}

impl Set {
    /// How the pack's manifest names them.
    pub fn label(&self) -> String {
        format!("{}+{}+{}+{}", self.surface.id, self.drawn.id, self.alpha.id, self.agreeing.id)
    }
}

pub fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.id == id)
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The model's file in `dir`, downloading it first when it is missing or does not match.
pub fn ensure(model: &Model, dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join(model.file);
    if path.is_file() {
        if sha256_of(&path).map_err(|e| format!("{}: {e}", path.display()))? == model.sha256 {
            return Ok(path);
        }
        eprintln!("[hd-pack] {} does not match its checksum; downloading it again", path.display());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    eprintln!("[hd-pack] downloading {} from {}", model.file, model.url);
    let part = dir.join(format!("{}.part", model.file));
    let result = sb4_kits::net::download(model.url, &part).and_then(|()| {
        let got = sha256_of(&part).map_err(|e| e.to_string())?;
        if got == model.sha256 {
            Ok(())
        } else {
            Err(format!("the downloaded {} has SHA-256 {got}, expected {}; it was not used", model.file, model.sha256))
        }
    });
    if let Err(e) = result {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}
