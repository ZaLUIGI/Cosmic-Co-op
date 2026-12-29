//! What setup finds on a Linux, and what it does about it.
//!
//! A Steam Deck is the system this was written for: SteamOS is Arch-based but read-only, has no
//! password set by default, ships no C compiler, no system headers and no development files of
//! the C library, and an update wipes whatever pacman put in. So nothing that building needs is
//! asked of the system's packages: the C toolchain (`toolchain.rs`) and SDL 3 (`libs.rs`) are
//! downloaded into FaceShip's own folder, with no administrator rights. The system's packages
//! are used only for what cannot be had otherwise (the Vulkan loader), and only on a system
//! where they can be installed and are kept: not on SteamOS, and only with a password that can
//! be given (root, sudo at a terminal, or the desktop's own password window, pkexec).
//!
//! The decision is a plain function of the facts ([`plan`]), tested here with a Steam Deck, an
//! Ubuntu 24.04 and an Arch with no `base-devel`; [`gather`] finds the facts on the real system.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::toolchain::sh_quote;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    Apt,
    Dnf,
    Pacman,
}

/// How the password can be given: not at all (root needs none), at a terminal, or in the
/// desktop's own window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elevate {
    Root,
    Sudo,
    Pkexec,
}

/// A library the system's packages can give.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    Vulkan,
    /// A Vulkan driver for the graphics card (the loader alone draws nothing).
    Driver,
    Sdl,
}

impl Want {
    pub fn name(self) -> &'static str {
        match self {
            Want::Vulkan => "the Vulkan loader",
            Want::Driver => "a Vulkan graphics driver",
            Want::Sdl => "SDL 3",
        }
    }
}

/// What was found.
#[derive(Clone, Debug)]
pub struct Facts {
    pub steamos: bool,
    /// A system whose files cannot be written (SteamOS, an image-based Fedora): packages put in
    /// are lost, or cannot be put in.
    pub immutable: bool,
    /// Whether a C compiler compiles and links a program (the reason it does not, if not).
    pub compiler: Result<(), String>,
    pub vulkan: bool,
    /// A Vulkan driver for a graphics card is installed (see [`vulkan_driver`]).
    pub driver: bool,
    /// Arch's packages with the Vulkan drivers of the graphics cards there are (see
    /// [`arch_vulkan_drivers`]).
    pub arch_drivers: Vec<&'static str>,
    pub sdl: bool,
    pub manager: Option<Manager>,
    pub elevate: Option<Elevate>,
    /// FaceShip has a toolchain and an SDL download for this processor.
    pub supported_processor: bool,
}

/// What is to be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The C toolchain is downloaded.
    pub toolchain: bool,
    /// SDL 3 is downloaded, unless a package gives it first.
    pub sdl: bool,
    /// The system's packages, each library with its own command (a package one system lacks does
    /// not stop the other), run with the password.
    pub packages: Vec<(Want, Vec<String>)>,
    pub elevate: Option<Elevate>,
    /// What the player is told before pressing Install.
    pub notes: Vec<String>,
}

/// `ID=steamos` and its kin, from `/etc/os-release`.
pub fn os_release_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let value = line.strip_prefix(key)?.strip_prefix('=')?;
        Some(value.trim().trim_matches(['"', '\'']).to_string())
    })
}

pub fn is_steamos(os_release: &str) -> bool {
    os_release_value(os_release, "ID").is_some_and(|id| id == "steamos" || id == "holo")
}

/// Systems whose system files are read-only: SteamOS, and those that boot an image (Fedora's
/// Silverblue and Kinoite, Bazzite, ChimeraOS).
pub fn is_immutable(os_release: &str, booted_from_image: bool) -> bool {
    let id = os_release_value(os_release, "ID").unwrap_or_default();
    let variant = os_release_value(os_release, "VARIANT_ID").unwrap_or_default();
    is_steamos(os_release) || booted_from_image || ["bazzite", "chimeraos"].contains(&id.as_str()) || ["silverblue", "kinoite", "sericea", "onyx", "coreos", "iot"].contains(&variant.as_str())
}

/// The package that gives `want`, as `manager` names it.
pub fn packages(manager: Manager, want: Want) -> &'static [&'static str] {
    match (manager, want) {
        (Manager::Apt, Want::Vulkan) => &["libvulkan1", "mesa-vulkan-drivers"],
        (Manager::Apt, Want::Sdl) => &["libsdl3-0"],
        // (Debian's and Fedora's Mesa has every maker's driver in one package; Arch's are the
        // cards' own, see `arch_vulkan_drivers`.)
        (Manager::Apt | Manager::Dnf, Want::Driver) => &["mesa-vulkan-drivers"],
        (Manager::Pacman, Want::Driver) => &[],
        (Manager::Dnf, Want::Vulkan) => &["vulkan-loader", "mesa-vulkan-drivers"],
        (Manager::Dnf, Want::Sdl) => &["SDL3"],
        (Manager::Pacman, Want::Vulkan) => &["vulkan-icd-loader"],
        (Manager::Pacman, Want::Sdl) => &["sdl3"],
    }
}

/// The command that installs `want`: the program, then its arguments.
pub fn command(manager: Manager, want: Want) -> Vec<String> {
    let (program, flags): (&str, &[&str]) = match manager {
        Manager::Apt => ("apt-get", &["install", "-y"]),
        Manager::Dnf => ("dnf", &["install", "-y"]),
        Manager::Pacman => ("pacman", &["-S", "--needed", "--noconfirm"]),
    };
    std::iter::once(program).chain(flags.iter().copied()).chain(packages(manager, want).iter().copied()).map(String::from).collect()
}

/// The command that installs a Vulkan driver: Mesa's on Debian and Fedora, the cards' own on Arch
/// (`arch_drivers`); none where there is nothing to install.
fn driver_command(manager: Manager, arch_drivers: &[&'static str]) -> Option<Vec<String>> {
    let mut command = command(manager, Want::Driver);
    if manager == Manager::Pacman {
        if arch_drivers.is_empty() {
            return None;
        }
        command.extend(arch_drivers.iter().map(|package| package.to_string()));
    }
    Some(command)
}

/// Arch's packages with the Vulkan drivers of the graphics cards whose makers' PCI numbers are
/// `makers`: AMD's and Intel's from Mesa, NVIDIA's own where its kernel module runs (`nvidia`, as
/// its libraries work with nothing else) and Mesa's for NVIDIA's cards otherwise.
pub fn arch_vulkan_drivers(makers: &[&str], nvidia: bool) -> Vec<&'static str> {
    let mut packages = Vec::new();
    for maker in makers {
        let package = match *maker {
            "0x1002" => "vulkan-radeon",
            "0x8086" => "vulkan-intel",
            "0x10de" if nvidia => "nvidia-utils",
            "0x10de" => "vulkan-nouveau",
            _ => continue,
        };
        if !packages.contains(&package) {
            packages.push(package);
        }
    }
    packages
}

/// The command as one line of a shell, to say to the player or to give `pkexec` once for all.
pub fn shell_line(command: &[String]) -> String {
    command.iter().map(|word| if word.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.=+".contains(&b)) { word.clone() } else { sh_quote(word) }).collect::<Vec<_>>().join(" ")
}

/// The decision, from the facts.
pub fn plan(facts: &Facts) -> Plan {
    let mut notes = Vec::new();
    if facts.steamos {
        notes.push("This is SteamOS: its system files are read-only, and an update wipes what is put into them. What setup downloads for building goes into Cosmic Co-op's own folder instead.".to_string());
    } else if facts.immutable {
        notes.push("This system's files are read-only (it boots from an image). What setup downloads for building goes into Cosmic Co-op's own folder instead.".to_string());
    }
    let toolchain = facts.compiler.is_err();
    if let Err(why) = &facts.compiler {
        // The compiler's own words can be a long line; what it downloads, how large it is and
        // that no password is asked are said once, where the installs are listed.
        let why = short(why.lines().next().filter(|line| !line.is_empty()).unwrap_or("none was found"), 90);
        if facts.supported_processor {
            notes.push(format!("No C compiler that works here ({why}): setup downloads its own, Zig {}, from ziglang.org.", crate::toolchain::ZIG_VERSION));
        } else {
            notes.push(format!("No C compiler that works here ({why}), and Cosmic Co-op has no toolchain of its own for this processor: install one with your system's packages (docs/BUILDING.md, \"Building on Linux\")."));
        }
    }
    let mut wanted = Vec::new();
    if !facts.vulkan {
        wanted.push(Want::Vulkan);
    }
    if !facts.driver {
        wanted.push(Want::Driver);
    }
    if !facts.sdl {
        wanted.push(Want::Sdl);
    }
    let may_install = !facts.immutable && facts.manager.is_some() && facts.elevate.is_some();
    let packages: Vec<(Want, Vec<String>)> = match facts.manager.filter(|_| may_install) {
        Some(manager) => wanted
            .iter()
            .filter_map(|want| match want {
                Want::Driver => driver_command(manager, &facts.arch_drivers).map(|command| (*want, command)),
                _ => Some((*want, command(manager, *want))),
            })
            .collect(),
        None => Vec::new(),
    };
    let sdl = !facts.sdl && facts.supported_processor;
    if sdl {
        // An SDL 3 older than 3.2 is installed, or none: either way the one the game needs is not.
        let note = if packages.iter().any(|(want, _)| *want == Want::Sdl) {
            "SDL 3.2 or newer is not installed. Where your system's package does not give it, setup takes Debian's build of it and puts it beside the programs."
        } else {
            "SDL 3.2 or newer is not installed: setup takes Debian's build of it and puts it beside the programs."
        };
        notes.push(note.to_string());
    }
    if !facts.vulkan {
        if packages.is_empty() {
            notes.push("The Vulkan loader (libvulkan.so.1) is missing and cannot be installed from here: the build goes on, but the game does not start until you install it with your system's packages (docs/BUILDING.md).".to_string());
        } else {
            notes.push("The Vulkan loader (libvulkan.so.1) is not installed: it comes from your system's packages, with your password. Without it the build goes on, and the game does not start until it is installed.".to_string());
        }
    }
    if !facts.driver {
        if packages.iter().any(|(want, _)| *want == Want::Driver) {
            notes.push("No Vulkan driver for the graphics card is installed: it comes from your system's packages, with your password. Without it the game does not start.".to_string());
        } else {
            notes.push("No Vulkan driver for the graphics card is installed, and setup cannot install one here: the game does not start until you install your card's with your system's packages (docs/BUILDING.md, \"Building on Linux\").".to_string());
        }
    }
    Plan { toolchain, sdl, packages, elevate: facts.elevate, notes }
}

/// `text`, cut after `most` characters where it is longer.
fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_string();
    }
    format!("{}…", text.chars().take(most).collect::<String>().trim_end())
}

/// Whether a Vulkan driver for a graphics card is installed, by the files such drivers leave for
/// the loader to find them. (Mesa's lavapipe, which draws on the processor, does not count.)
#[cfg(target_os = "linux")]
fn vulkan_driver() -> bool {
    let mut dirs: Vec<std::path::PathBuf> = ["/etc", "/usr/share", "/usr/local/share", "/usr/local/etc", "/run/opengl-driver/share"].iter().map(std::path::PathBuf::from).collect();
    dirs.extend(std::env::var_os("XDG_DATA_DIRS").iter().flat_map(std::env::split_paths));
    dirs.iter().filter_map(|dir| std::fs::read_dir(dir.join("vulkan/icd.d")).ok()).flatten().flatten().any(|file| {
        let name = file.file_name().to_string_lossy().to_ascii_lowercase();
        name.ends_with(".json") && !name.starts_with("lvp_")
    })
}

/// The PCI numbers of the makers of the graphics cards there are.
#[cfg(target_os = "linux")]
fn card_makers() -> Vec<String> {
    let Ok(cards) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
    cards.flatten().filter_map(|card| std::fs::read_to_string(card.path().join("device/vendor")).ok()).map(|maker| maker.trim().to_string()).collect()
}

/// Finds the facts on this system.
#[cfg(target_os = "linux")]
pub fn gather() -> Facts {
    use crate::build::{command, find_on_path, on_a_terminal};
    let os_release = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    let on = |name: &str| find_on_path(name, std::env::var_os("PATH").as_deref()).is_some();
    let manager = if on("apt-get") {
        Some(Manager::Apt)
    } else if on("dnf") {
        Some(Manager::Dnf)
    } else if on("pacman") {
        Some(Manager::Pacman)
    } else {
        None
    };
    let root = command("id").arg("-u").output().is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "0");
    let sudo_without_a_password = on("sudo") && command("sudo").args(["-n", "true"]).output().is_ok_and(|out| out.status.success());
    let elevate = if root {
        Some(Elevate::Root)
    } else if on("sudo") && (on_a_terminal() || sudo_without_a_password) {
        Some(Elevate::Sudo)
    } else if on("pkexec") {
        Some(Elevate::Pkexec)
    } else {
        None
    };
    Facts {
        steamos: is_steamos(&os_release),
        immutable: is_immutable(&os_release, std::path::Path::new("/run/ostree-booted").exists()),
        compiler: crate::toolchain::system_cc_works(),
        vulkan: crate::libs::system_has("libvulkan.so.1"),
        driver: vulkan_driver(),
        arch_drivers: {
            let makers = card_makers();
            arch_vulkan_drivers(&makers.iter().map(String::as_str).collect::<Vec<_>>(), std::path::Path::new("/sys/module/nvidia").is_dir())
        },
        sdl: crate::libs::system_sdl_version().is_some_and(|version| version >= crate::libs::SDL_OLDEST),
        manager,
        elevate,
        supported_processor: crate::toolchain::pin().is_some(),
    }
}

/// A new folder of the player's own, which only they can open, for the package commands' report
/// (in the temporary folder: made there, it is no other's, and nothing was in its place).
#[cfg(target_os = "linux")]
fn report_folder() -> Option<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.subsec_nanos());
    let temp = std::env::temp_dir();
    (0..100).find_map(|n| {
        let folder = temp.join(format!("sb4-packages-{}-{nanos}-{n}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&folder).ok().map(|()| folder)
    })
}

/// Runs the package commands of a plan; the names of what could not be installed (the password
/// was refused, there is no such package, no network).
#[cfg(target_os = "linux")]
pub fn run_packages(commands: &[(Want, Vec<String>)], elevate: Elevate) -> Vec<&'static str> {
    use crate::build::{command, find_on_path, on_a_terminal};
    let mut failed = Vec::new();
    // (Sudo with no terminal is sudo that asks no password, the only way it is chosen then: where
    // there is no pkexec, its commands go through sudo below, one by one, as on a terminal.)
    let pkexec = || find_on_path("pkexec", std::env::var_os("PATH").as_deref()).is_some();
    if elevate == Elevate::Pkexec || (elevate == Elevate::Sudo && !on_a_terminal() && pkexec()) {
        // No terminal for a password to be typed in (setup's window): the desktop asks in a
        // window of its own, once for all of them. Each command that fails writes its number to a
        // file of this program's, so that it is told which (the script's own status is its last's).
        // The file is in a folder of the player's own, made new for it: none other can put
        // anything in its place, and the file root makes there can be taken away again. (With no
        // such folder, the commands go one after another while they succeed, and all are told
        // failed if one is.)
        let folder = report_folder();
        let report = folder.as_ref().map(|folder| folder.join("failed.txt"));
        let script = match &report {
            Some(report) => {
                let at = shell_line(&[report.to_string_lossy().into_owned()]);
                commands.iter().enumerate().map(|(i, (_, args))| format!("{{ {}; }} || echo {i} >> {at}", shell_line(args))).collect::<Vec<_>>().join("; ")
            }
            None => commands.iter().map(|(_, args)| shell_line(args)).collect::<Vec<_>>().join(" && "),
        };
        println!("Asking for your password in the desktop's own window ...");
        let ran = command("pkexec").args(["sh", "-c", &script]).status().is_ok_and(|status| status.success());
        let told = report.and_then(|report| std::fs::read_to_string(report).ok()).unwrap_or_default();
        if let Some(folder) = &folder {
            let _ = std::fs::remove_dir_all(folder);
        }
        if !ran {
            println!("{}", if folder.is_some() { "The packages were not installed (a refused or cancelled password)." } else { "The packages were not all installed (a refused or cancelled password, or a command that failed)." });
            failed.extend(commands.iter().map(|(want, _)| want.name()));
            return failed;
        }
        for (want, args) in told.lines().filter_map(|line| line.trim().parse::<usize>().ok()).filter_map(|i| commands.get(i)) {
            println!("`{}` did not succeed (a package this system does not have, or no network).", shell_line(args));
            failed.push(want.name());
        }
        return failed;
    }
    for (want, args) in commands {
        let mut run = if elevate == Elevate::Root {
            command(&args[0])
        } else {
            let mut sudo = command("sudo");
            sudo.arg(&args[0]);
            sudo
        };
        let ok = run.args(&args[1..]).status().is_ok_and(|status| status.success());
        if !ok {
            println!("`{}` did not succeed.", shell_line(args));
            failed.push(want.name());
        }
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEAMOS: &str = "NAME=\"SteamOS\"\nPRETTY_NAME=\"SteamOS\"\nID=steamos\nID_LIKE=arch\nVARIANT_ID=steamdeck\n";
    const UBUNTU: &str = "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nID=ubuntu\nID_LIKE=debian\n";
    const ARCH: &str = "NAME=\"Arch Linux\"\nID=arch\n";

    fn facts(os: &str) -> Facts {
        Facts {
            steamos: is_steamos(os),
            immutable: is_immutable(os, false),
            compiler: Ok(()),
            vulkan: true,
            driver: true,
            arch_drivers: Vec::new(),
            sdl: true,
            manager: None,
            elevate: None,
            supported_processor: true,
        }
    }

    #[test]
    fn each_makers_card_gets_its_own_vulkan_driver_on_arch() {
        assert_eq!(arch_vulkan_drivers(&["0x1002", "0x1002"], false), ["vulkan-radeon"]);
        assert_eq!(arch_vulkan_drivers(&["0x8086", "0x10de"], true), ["vulkan-intel", "nvidia-utils"]);
        assert_eq!(arch_vulkan_drivers(&["0x10de"], false), ["vulkan-nouveau"]);
        assert_eq!(arch_vulkan_drivers(&["0x1af4"], false), [""; 0], "a virtual machine's");
    }

    #[test]
    fn a_missing_vulkan_driver_is_installed_for_the_cards_there_are() {
        // Arch with the loader but no driver for its AMD card: the card's own package.
        let arch = Facts { driver: false, arch_drivers: vec!["vulkan-radeon"], manager: Some(Manager::Pacman), elevate: Some(Elevate::Sudo), ..facts(ARCH) };
        let got = plan(&arch);
        assert_eq!(got.packages, [(Want::Driver, ["pacman", "-S", "--needed", "--noconfirm", "vulkan-radeon"].map(String::from).to_vec())]);
        // No card it knows: nothing to install, and the player is told.
        let unknown = Facts { arch_drivers: Vec::new(), ..arch };
        assert!(plan(&unknown).packages.is_empty());
        assert!(plan(&unknown).notes.iter().any(|note| note.contains("cannot install one here")));
        // Ubuntu: Mesa's package has every maker's.
        let ubuntu = Facts { driver: false, manager: Some(Manager::Apt), elevate: Some(Elevate::Sudo), ..facts(UBUNTU) };
        assert_eq!(plan(&ubuntu).packages[0].1, ["apt-get", "install", "-y", "mesa-vulkan-drivers"]);
    }

    #[test]
    fn steamos_is_known_by_its_release_file_and_so_are_the_image_based_systems() {
        assert!(is_steamos(STEAMOS) && !is_steamos(ARCH) && !is_steamos(UBUNTU));
        assert!(is_immutable(STEAMOS, false) && !is_immutable(ARCH, false) && is_immutable(UBUNTU, true));
        assert!(is_immutable("ID=fedora\nVARIANT_ID=silverblue\n", false));
        assert_eq!(os_release_value(UBUNTU, "VERSION_ID").as_deref(), Some("24.04"));
    }

    #[test]
    fn a_steam_deck_downloads_everything_and_is_never_asked_for_a_password() {
        // The report: no compiler that works, SDL 3 and the Vulkan loader there, pacman refused.
        let deck = Facts { compiler: Err("cc: No such file or directory".into()), manager: Some(Manager::Pacman), elevate: Some(Elevate::Pkexec), ..facts(STEAMOS) };
        let got = plan(&deck);
        assert!(got.toolchain && !got.sdl && got.packages.is_empty());
        assert!(got.notes[0].starts_with("This is SteamOS") && got.notes[0].contains("Cosmic Co-op's own folder"));
        assert!(got.notes.iter().any(|note| note.contains("downloads its own")));
        // Each thing is said once: where it all goes by the first note, and what is downloaded,
        // its size and that no password is asked where the installs are listed, not here.
        assert_eq!(got.notes.len(), 2);
        assert!(!got.notes.iter().any(|note| note.contains("password") || note.contains("MB")), "{:?}", got.notes);
        assert!(!got.notes[1].contains("folder"), "{}", got.notes[1]);
        // Even with the Vulkan loader missing, SteamOS is not written to.
        let without = Facts { vulkan: false, ..deck };
        assert!(plan(&without).packages.is_empty());
        assert!(plan(&without).notes.iter().any(|note| note.contains("cannot be installed from here")));
    }


    #[test]
    fn an_ubuntu_24_04_downloads_the_toolchain_and_sdl_and_asks_for_the_loader_alone() {
        let ubuntu = Facts { compiler: Err("cc not found".into()), vulkan: false, sdl: false, manager: Some(Manager::Apt), elevate: Some(Elevate::Sudo), ..facts(UBUNTU) };
        let got = plan(&ubuntu);
        assert!(got.toolchain && got.sdl);
        // The system's SDL package is tried too (a newer Ubuntu has one), each with its own command.
        let wants: Vec<Want> = got.packages.iter().map(|(want, _)| *want).collect();
        assert_eq!(wants, [Want::Vulkan, Want::Sdl]);
        assert_eq!(got.packages[0].1, ["apt-get", "install", "-y", "libvulkan1", "mesa-vulkan-drivers"]);
    }

    #[test]
    fn an_arch_with_no_base_devel_gets_the_toolchain_and_keeps_what_it_has() {
        let arch = Facts { compiler: Err("cc: command not found".into()), manager: Some(Manager::Pacman), elevate: Some(Elevate::Sudo), ..facts(ARCH) };
        let got = plan(&arch);
        assert!(got.toolchain && !got.sdl && got.packages.is_empty());
        // Nothing missing, no system package asked for.
        assert_eq!(command(Manager::Pacman, Want::Sdl), ["pacman", "-S", "--needed", "--noconfirm", "sdl3"]);
    }

    #[test]
    fn a_system_with_a_working_compiler_and_libraries_needs_nothing() {
        let ready = Facts { manager: Some(Manager::Dnf), elevate: Some(Elevate::Sudo), ..facts(ARCH) };
        assert_eq!(plan(&ready), Plan { toolchain: false, sdl: false, packages: Vec::new(), elevate: Some(Elevate::Sudo), notes: Vec::new() });
    }

    #[test]
    fn no_way_to_give_a_password_means_no_package_is_offered() {
        let nobody = Facts { vulkan: false, manager: Some(Manager::Apt), elevate: None, ..facts(UBUNTU) };
        let got = plan(&nobody);
        assert!(got.packages.is_empty());
        assert!(got.notes.iter().any(|note| note.contains("cannot be installed from here")));
    }

    #[test]
    fn the_notes_stay_short_whatever_the_compiler_said() {
        // A compiler that is there and fails says a long line: the note keeps its start.
        let long = format!("/usr/bin/ld: cannot find crt1.o: {}", "No such file or directory ".repeat(12));
        let bazzite = Facts { immutable: true, compiler: Err(long), vulkan: false, sdl: false, ..facts(ARCH) };
        let notes = plan(&bazzite).notes;
        assert_eq!(notes.len(), 4);
        for note in &notes {
            assert!(note.chars().count() <= 215, "{} characters: {note}", note.chars().count());
        }
        assert!(notes[1].contains("cannot find crt1.o") && notes[1].contains('…') && notes[1].ends_with("from ziglang.org."));
        assert_eq!(short("as it is", 90), "as it is");
        assert_eq!(short("one two three", 8), "one two…");
        // An SDL 3 that is too old is not "not installed": the one the game needs is.
        assert!(notes[2].starts_with("SDL 3.2 or newer is not installed: setup takes Debian's build"));
        // Where the system's package is tried first, the note says so.
        let ubuntu = Facts { sdl: false, manager: Some(Manager::Apt), elevate: Some(Elevate::Sudo), ..facts(UBUNTU) };
        assert!(plan(&ubuntu).notes[0].contains("Where your system's package does not give it"));
    }

    #[test]
    fn commands_are_said_as_a_shell_takes_them() {
        assert_eq!(shell_line(&command(Manager::Dnf, Want::Vulkan)), "dnf install -y vulkan-loader mesa-vulkan-drivers");
        assert_eq!(shell_line(&["a b".to_string(), "it's".to_string()]), "'a b' 'it'\\''s'");
    }
}
