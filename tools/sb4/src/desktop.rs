//! Linux: what `sb4 build` gives the desktop. The launcher gets an entry in the desktop's app menu,
//! and the game gets a hidden one that gives its window a name and an icon in the dock. Both are
//! `.desktop` files named for the programs' app ids (`sb4_settings::product`), written in the
//! player's own applications folder. The game's SDL 3 is looked for here too: on Linux it comes
//! from the system, not from SDL's own releases.

use std::path::{Path, PathBuf};

/// One program's entry.
pub struct Entry<'a> {
    /// The program's app id: the file is called after it, and the desktop matches windows to it.
    pub id: &'a str,
    pub name: &'a str,
    pub comment: &'a str,
    pub program: &'a Path,
    pub icon: &'a Path,
    /// Listed in the app menu (the launcher), or only there to name the game's window.
    pub listed: bool,
}

/// A string value, escaped as the desktop entry format reads one.
fn value(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t").replace('\r', "\\r")
}

/// The program as the entry's `Exec` key starts it: quoted, with what the quotes would read
/// otherwise escaped, and `%` doubled (it begins the format's field codes).
fn exec(program: &Path) -> String {
    let mut quoted = String::from("\"");
    for c in program.to_string_lossy().chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                quoted.push('\\');
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    value(&quoted)
}

/// The entry's file.
pub fn text(entry: &Entry) -> String {
    let mut text = String::from("[Desktop Entry]\nType=Application\n");
    text += &format!("Name={}\n", value(entry.name));
    text += &format!("Comment={}\n", value(entry.comment));
    text += &format!("Exec={}\n", exec(entry.program));
    // Left out of the menu when the program is gone (a clean build folder).
    text += &format!("TryExec={}\n", value(&entry.program.to_string_lossy()));
    text += &format!("Icon={}\n", value(&entry.icon.to_string_lossy()));
    text += &format!("StartupWMClass={}\nTerminal=false\nCategories=Game;\n", entry.id);
    if !entry.listed {
        text += "NoDisplay=true\n";
    }
    text
}

/// The player's own applications folder: `$XDG_DATA_HOME/applications`, else
/// `~/.local/share/applications`.
pub fn applications_dir() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let data = data.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local").join("share")))?;
    Some(data.join("applications"))
}

/// Writes the entries in the applications folder; the files written.
pub fn install(entries: &[Entry]) -> Result<Vec<PathBuf>, String> {
    let dir = applications_dir().ok_or("there is no home folder to put the app menu's entries in")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    entries
        .iter()
        .map(|entry| {
            let file = dir.join(format!("{}.desktop", entry.id));
            std::fs::write(&file, text(entry)).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok(file)
        })
        .collect()
}

/// The SDL 3 library the game will load (`libSDL3.so.0`), and where: one beside the game
/// first, as the game looks, else the system's as its loader finds it. None when there is none.
pub fn sdl3(beside: &Path) -> Option<PathBuf> {
    const LIBRARY: &str = "libSDL3.so.0";
    if beside.join(LIBRARY).is_file() {
        return Some(beside.join(LIBRARY));
    }
    // The loader's own list of the system's libraries: this processor's (its tag in the list,
    // and the folder Debian and Ubuntu keep them in).
    let (tag, folder) = if std::env::consts::ARCH == "aarch64" { ("AArch64", "/usr/lib/aarch64-linux-gnu") } else { ("x86-64", "/usr/lib/x86_64-linux-gnu") };
    for ldconfig in ["ldconfig", "/sbin/ldconfig", "/usr/sbin/ldconfig"] {
        let Ok(out) = std::process::Command::new(ldconfig).arg("-p").output() else { continue };
        let listed = String::from_utf8_lossy(&out.stdout).lines().find_map(|line| {
            let (name, path) = line.trim().split_once(" => ")?;
            (name.starts_with(LIBRARY) && name.contains(tag)).then(|| PathBuf::from(path.trim()))
        });
        if listed.is_some() {
            return listed;
        }
        break;
    }
    [folder, "/usr/lib64", "/usr/lib", "/usr/local/lib", "/usr/local/lib64"]
        .iter()
        .map(|dir| Path::new(dir).join(LIBRARY))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_starts_its_program_whatever_its_folder_is_called() {
        let entry = Entry {
            id: "sb4-launcher",
            name: "Cosmic Co-op Launcher",
            comment: "Settings, game files and Play",
            program: Path::new("/home/me/my games/50% \"done\"/$x/target/release/sb4-launcher"),
            icon: Path::new("/home/me/my games/sb4-launcher.png"),
            listed: true,
        };
        let text = text(&entry);
        assert!(text.starts_with("[Desktop Entry]\nType=Application\nName=Cosmic Co-op Launcher\n"), "{text}");
        // Quoted; the quote and the dollar escaped for the quotes, each backslash then escaped
        // again for the file, and the percent sign doubled.
        assert!(text.contains("Exec=\"/home/me/my games/50%% \\\\\"done\\\\\"/\\\\$x/target/release/sb4-launcher\"\n"), "{text}");
        assert!(text.contains("TryExec=/home/me/my games/50% \"done\"/$x/target/release/sb4-launcher\n"), "{text}");
        assert!(text.contains("Icon=/home/me/my games/sb4-launcher.png\nStartupWMClass=sb4-launcher\n"), "{text}");
        assert!(!text.contains("NoDisplay"));
        let hidden = super::text(&Entry { listed: false, ..entry });
        assert!(hidden.ends_with("NoDisplay=true\n"), "{hidden}");
    }
}
