//! What a player chose to have built and fetched: the HD texture pack and each upscaler kit.
//!
//! The choices are kept in a small text file in the checkout (`hd/choices.txt`, which git
//! ignores like the rest of `hd/`), so that the next `sb4 build` and the launcher's updates keep
//! them. `sb4 build` writes it when it is given a choice or asks for one, and the launcher's
//! Updates screen changes it. A part with no line in it has not been chosen yet.
//!
//! Turning a part off never removes what is built: the finished pack and the fetched kits stay
//! where they are and in use, and an update only leaves them alone. Turning one on builds or
//! fetches it at the next build (the pack goes on where its last build stopped).

use std::path::{Path, PathBuf};

/// The file the choices are kept in, inside `<checkout>/hd/`.
pub const CHOICES_FILE: &str = "choices.txt";

/// What the build can leave out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The HD texture pack: every texture upscaled on the graphics card.
    Hd,
    /// AMD's FSR kit.
    Fsr,
    /// Intel's XeSS kit.
    Xess,
    /// NVIDIA's DLSS kit: Streamline with DLSS, Ray Reconstruction, frame generation and Reflex.
    Dlss,
}

impl Part {
    pub const ALL: [Part; 4] = [Part::Hd, Part::Fsr, Part::Xess, Part::Dlss];

    /// The name the file and the command line (`--dlss`, `--no-dlss`) use. The three kits are
    /// named as their folders in `hd/kits` are.
    pub fn id(self) -> &'static str {
        match self {
            Part::Hd => "hd",
            Part::Fsr => "fsr",
            Part::Xess => "xess",
            Part::Dlss => "dlss",
        }
    }

    pub fn from_id(id: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.id() == id)
    }

    /// The name shown to a player.
    pub fn title(self) -> &'static str {
        match self {
            Part::Hd => "HD texture pack",
            Part::Fsr => "AMD FSR",
            Part::Xess => "Intel XeSS",
            Part::Dlss => "NVIDIA DLSS",
        }
    }

    /// Whether this is one of the upscaler kits (fetched into `hd/kits`).
    pub fn is_kit(self) -> bool {
        self != Part::Hd
    }
}

/// What must be said where DLSS is chosen: NVIDIA's own terms, and what its programs do at each
/// start of the game (see PLAN.md, "Upscalers").
#[cfg(not(target_os = "linux"))]
pub const DLSS_NOTICE: &str = "NVIDIA's programs come under NVIDIA's own licences, which come with them in hd/kits/dlss. While DLSS is on in the game, NVIDIA's driver updater runs at each start and contacts NVIDIA.";
/// (On Linux the driver's NGX starts its updater, `nvidia-ngx-updater`, which by NVIDIA's driver
/// README downloads only where the system's NGX configuration allows it.)
#[cfg(target_os = "linux")]
pub const DLSS_NOTICE: &str = "NVIDIA's programs come under NVIDIA's own licences, which come with them in hd/kits/dlss. While DLSS is on in the game, NVIDIA's driver updater runs at each start; NVIDIA's driver README says it contacts NVIDIA only where the system's NGX configuration allows it (allow_ngx_updater in nvidia-ngx-conf.json).";

/// What the DLSS kit downloads, for the launcher to say (`sb4-kits` has a test that it is what the
/// kit's table says): Streamline's release on Windows, DLSS's Linux programs on Linux.
#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
pub const DLSS_DOWNLOAD: &str = "276 MB";
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub const DLSS_DOWNLOAD: &str = "108 MB";

/// What the DLSS kit gives, in a few words: on Linux no frame generation (nor Streamline's
/// Reflex: the game's own is used there).
pub const DLSS_GIVES: &str = if cfg!(windows) {
    "DLSS upscaling with Ray Reconstruction (the path tracer's denoiser), frame generation and Reflex"
} else {
    "DLSS upscaling with Ray Reconstruction (the path tracer's denoiser)"
};

/// How long the HD texture pack takes, in a few words.
pub const HD_TIME_SHORT: &str = "about 50 minutes on a fast graphics card and possibly hours on Steam Deck";

/// How long the HD texture pack takes, as a player is told before choosing it.
pub const HD_TIME: &str = "it upscales every texture on the GPU. This takes about 50 minutes on a fast card and can take hours on Steam Deck. An interrupted build resumes where it stopped";

/// What the player has chosen, part by part: `None` is not chosen yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub hd: Option<bool>,
    pub fsr: Option<bool>,
    pub xess: Option<bool>,
    pub dlss: Option<bool>,
}

/// What a build does about each part, once the choices and the defaults are settled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub hd: bool,
    pub fsr: bool,
    pub xess: bool,
    pub dlss: bool,
}

impl Wanted {
    pub fn get(&self, part: Part) -> bool {
        match part {
            Part::Hd => self.hd,
            Part::Fsr => self.fsr,
            Part::Xess => self.xess,
            Part::Dlss => self.dlss,
        }
    }

    pub fn set(&mut self, part: Part, on: bool) {
        match part {
            Part::Hd => self.hd = on,
            Part::Fsr => self.fsr = on,
            Part::Xess => self.xess = on,
            Part::Dlss => self.dlss = on,
        }
    }

    /// Whether any upscaler kit is wanted.
    pub fn any_kit(&self) -> bool {
        self.fsr || self.xess || self.dlss
    }
}

impl Choices {
    pub fn get(&self, part: Part) -> Option<bool> {
        match part {
            Part::Hd => self.hd,
            Part::Fsr => self.fsr,
            Part::Xess => self.xess,
            Part::Dlss => self.dlss,
        }
    }

    pub fn set(&mut self, part: Part, on: bool) {
        match part {
            Part::Hd => self.hd = Some(on),
            Part::Fsr => self.fsr = Some(on),
            Part::Xess => self.xess = Some(on),
            Part::Dlss => self.dlss = Some(on),
        }
    }

    /// The parts that are not chosen yet.
    pub fn undecided(&self) -> Vec<Part> {
        Part::ALL.into_iter().filter(|part| self.get(*part).is_none()).collect()
    }

    /// What a part is when it is not chosen: the HD pack is wanted where one is finished or
    /// begun (an update goes on with it, as updates always did) and not otherwise, a kit where it
    /// is fetched already, and FSR and XeSS (which run on any graphics card) otherwise. DLSS is
    /// wanted by default only on a PC with an NVIDIA graphics card, `nvidia`, as its programs
    /// need one and it is 276 MB.
    pub fn fallback(part: Part, checkout: &Path, nvidia: bool) -> bool {
        match part {
            Part::Hd => crate::is_wanted(checkout),
            Part::Dlss => crate::kit_fetched(&crate::kits_dir_in_checkout(checkout), part.id()) || nvidia,
            Part::Fsr | Part::Xess => true,
        }
    }

    /// What each part comes to: the player's choice, else the fallback.
    pub fn wanted(&self, checkout: &Path, nvidia: bool) -> Wanted {
        let of = |part| self.get(part).unwrap_or_else(|| Choices::fallback(part, checkout, nvidia));
        Wanted { hd: of(Part::Hd), fsr: of(Part::Fsr), xess: of(Part::Xess), dlss: of(Part::Dlss) }
    }

    pub fn parse(text: &str) -> Choices {
        let mut choices = Choices::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let on = match value.trim().trim_matches('"').to_ascii_lowercase().as_str() {
                "yes" | "true" | "on" => true,
                "no" | "false" | "off" => false,
                _ => continue,
            };
            if let Some(part) = Part::from_id(key.trim()) {
                choices.set(part, on);
            }
        }
        choices
    }

    pub fn to_text(&self) -> String {
        let mut text = String::from("# What `sb4 build` builds and fetches, and what the launcher's updates keep up to date.\n# Written by `sb4 build` and the launcher's Updates screen; yes or no for each part.\n");
        for part in Part::ALL {
            if let Some(on) = self.get(part) {
                text.push_str(&format!("{} = {}\n", part.id(), if on { "yes" } else { "no" }));
            }
        }
        text
    }

    /// The file of a checkout.
    pub fn path(checkout: &Path) -> PathBuf {
        checkout.join("hd").join(CHOICES_FILE)
    }

    /// The choices of a checkout: nothing chosen where there is no file, or it cannot be read
    /// (a damaged file is the same as none, and the next build asks again).
    pub fn read(checkout: &Path) -> Choices {
        std::fs::read_to_string(Choices::path(checkout)).map(|text| Choices::parse(&text)).unwrap_or_default()
    }

    /// Keeps the choices in the checkout's file, whole or not at all.
    pub fn write(&self, checkout: &Path) -> std::io::Result<()> {
        let path = Choices::path(checkout);
        let dir = path.parent().unwrap_or(checkout);
        std::fs::create_dir_all(dir)?;
        let part = dir.join(format!("{CHOICES_FILE}.part"));
        std::fs::write(&part, self.to_text()).and_then(|()| std::fs::rename(&part, &path)).inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
    }
}

/// Whether the display adapters named in `text` (what Windows' registry lists under the display
/// class, one `DriverDesc` line each, or any other listing of the cards) include an NVIDIA one.
pub fn names_an_nvidia_card(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains("nvidia") || line.contains("geforce")
    })
}

/// Whether this PC has an NVIDIA graphics card. A guess made without any extra software: on
/// Windows the display adapters Windows lists, elsewhere the NVIDIA driver's own folder. When it
/// cannot tell, no.
pub fn nvidia_card() -> bool {
    #[cfg(windows)]
    {
        // The display class of the device registry: every graphics adapter has a key with its
        // name. `reg` comes with Windows.
        use std::os::windows::process::CommandExt;
        // (No console window of its own: the launcher, which asks too, has none.)
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let listing = std::process::Command::new("reg")
            .args(["query", r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}", "/s", "/v", "DriverDesc"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        listing.is_ok_and(|out| out.status.success() && names_an_nvidia_card(&String::from_utf8_lossy(&out.stdout)))
    }
    #[cfg(not(windows))]
    {
        Path::new("/proc/driver/nvidia/version").is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-choices-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn choices_are_kept_and_read_back() {
        let dir = checkout("kept");
        assert_eq!(Choices::read(&dir), Choices::default(), "no file: nothing chosen");
        assert_eq!(Choices::default().undecided(), Part::ALL);
        let mut choices = Choices::default();
        choices.set(Part::Hd, false);
        choices.set(Part::Dlss, true);
        choices.write(&dir).unwrap();
        assert!(dir.join("hd").join("choices.txt").is_file());
        let read = Choices::read(&dir);
        assert_eq!(read, choices);
        assert_eq!(read.undecided(), [Part::Fsr, Part::Xess]);
        // Another choice replaces the file whole.
        choices.set(Part::Hd, true);
        choices.write(&dir).unwrap();
        assert_eq!(Choices::read(&dir).hd, Some(true));
        assert!(!dir.join("hd").join("choices.txt.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_chooses_nothing_it_cannot_read() {
        let text = "# note\nhd = maybe\nfsr yes\nxess = \"no\"\ndlss = TRUE\nsomething = yes\n\u{0}garbage";
        let choices = Choices::parse(text);
        assert_eq!(choices, Choices { hd: None, fsr: None, xess: Some(false), dlss: Some(true) });
        assert_eq!(Choices::parse(&choices.to_text()), choices);
    }

    #[test]
    fn what_is_not_chosen_follows_what_is_there_and_the_card() {
        let dir = checkout("fallback");
        let none = Choices::default();
        // A fresh checkout: no pack, DLSS only with an NVIDIA card, the other kits as ever.
        assert_eq!(none.wanted(&dir, false), Wanted { hd: false, fsr: true, xess: true, dlss: false });
        assert_eq!(none.wanted(&dir, true), Wanted { hd: false, fsr: true, xess: true, dlss: true });
        // A pack begun, and a DLSS kit fetched: an update goes on with them.
        let next = crate::sibling(&crate::pack_dir_in_checkout(&dir), "next");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join(crate::BUILD_NOTE), b"x").unwrap();
        let dlss = crate::kits_dir_in_checkout(&dir).join("dlss");
        std::fs::create_dir_all(&dlss).unwrap();
        std::fs::write(dlss.join(crate::KIT_STAMP), b"x").unwrap();
        assert_eq!(none.wanted(&dir, false), Wanted { hd: true, fsr: true, xess: true, dlss: true });
        // What was chosen wins over all of it.
        let off = Choices { hd: Some(false), fsr: Some(false), xess: Some(false), dlss: Some(false) };
        assert_eq!(off.wanted(&dir, true), Wanted::default());
        assert!(!off.wanted(&dir, true).any_kit());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_parts_are_named_as_the_command_line_names_them() {
        for part in Part::ALL {
            assert_eq!(Part::from_id(part.id()), Some(part));
        }
        assert_eq!(Part::from_id("pack"), None);
        assert!(Part::Dlss.is_kit() && !Part::Hd.is_kit());
    }

    #[test]
    fn an_nvidia_card_is_told_from_the_listing_of_adapters() {
        let nvidia = "    DriverDesc    REG_SZ    NVIDIA GeForce RTX 4070\r\n";
        let amd = "    DriverDesc    REG_SZ    AMD Radeon RX 7900 XT\r\n    DriverDesc    REG_SZ    Microsoft Basic Display Adapter\r\n";
        assert!(names_an_nvidia_card(nvidia));
        assert!(names_an_nvidia_card(&format!("{amd}{nvidia}")), "one of two cards");
        assert!(!names_an_nvidia_card(amd));
        assert!(!names_an_nvidia_card(""));
    }
}
