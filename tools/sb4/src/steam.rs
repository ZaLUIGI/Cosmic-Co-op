//! FaceShip as a non-Steam game, for Steam's Big Picture and the Steam Deck's Game Mode: an entry in
//! every Steam user's `config/shortcuts.vdf`, the file Steam's own "Add a Non-Steam Game" writes.
//! An entry for the same program is updated, not doubled, and keeps what the player set on it
//! (launch options, hidden, last played). Steam keeps the list in memory while it runs and writes
//! it over the file, so the file is only written while Steam is closed. The file before is kept
//! as `shortcuts.vdf.bak`, and one that is not as Steam writes it (cut short, text that is not
//! UTF-8) is left alone.
//!
//! The file is Steam's binary key-value format: a map is `00 <name> NUL <entries> 08`, a string
//! `01 <name> NUL <value> NUL`, a 32-bit integer `02 <name> NUL <4 bytes LE>`, a 64-bit one
//! `07 <name> NUL <8 bytes LE>`. The app id Steam gives a shortcut is the CRC-32 of the quoted
//! program and the name, with the top bit set. Its icon is the launcher's PNG on Linux (Steam
//! cannot take one from a Linux program) and the program itself on Windows.
//!
//! The format and the rules come from mkw-recomp's `tools/prepare/steam.py` (MIT, by Adrià, who
//! contributes this port).

use std::path::{Path, PathBuf};

/// A value in the file.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Map(Vec<(String, Value)>),
    Text(String),
    Int(i32),
    Long(u64),
}

/// Maps within one another in a file of Steam's own: the list, an entry, its tags. One nested much
/// deeper is not Steam's (a file of zeros, which a power loss can leave, is a map in a map all the
/// way).
const DEEPEST: usize = 16;

/// The entries of the map that starts at `i`, `depth` maps down, and where it ends.
fn read_map(b: &[u8], mut i: usize, depth: usize) -> Result<(Vec<(String, Value)>, usize), String> {
    let bad = || "the shortcuts file is cut short or not one Steam wrote".to_string();
    // Steam writes UTF-8; anything else is not decoded and written back changed.
    let utf8 = |s: &[u8]| std::str::from_utf8(s).map(str::to_owned).map_err(|_| "the shortcuts file has text that is not UTF-8, as Steam writes it".to_string());
    let mut out = Vec::new();
    loop {
        let kind = *b.get(i).ok_or_else(bad)?;
        i += 1;
        if kind == 0x08 {
            return Ok((out, i));
        }
        let end = i + b[i..].iter().position(|&c| c == 0).ok_or_else(bad)?;
        let key = utf8(&b[i..end])?;
        i = end + 1;
        let value = match kind {
            0x00 if depth < DEEPEST => {
                let (map, next) = read_map(b, i, depth + 1)?;
                i = next;
                Value::Map(map)
            }
            0x01 => {
                let end = i + b[i..].iter().position(|&c| c == 0).ok_or_else(bad)?;
                let text = utf8(&b[i..end])?;
                i = end + 1;
                Value::Text(text)
            }
            0x02 => {
                let v = i32::from_le_bytes(b.get(i..i + 4).ok_or_else(bad)?.try_into().unwrap());
                i += 4;
                Value::Int(v)
            }
            0x07 => {
                let v = u64::from_le_bytes(b.get(i..i + 8).ok_or_else(bad)?.try_into().unwrap());
                i += 8;
                Value::Long(v)
            }
            _ => return Err(bad()),
        };
        out.push((key, value));
    }
}

fn write_map(map: &[(String, Value)], out: &mut Vec<u8>) {
    for (key, value) in map {
        let kind = match value {
            Value::Map(_) => 0x00,
            Value::Text(_) => 0x01,
            Value::Int(_) => 0x02,
            Value::Long(_) => 0x07,
        };
        out.push(kind);
        out.extend_from_slice(key.as_bytes());
        out.push(0);
        match value {
            Value::Map(m) => write_map(m, out),
            Value::Text(t) => {
                out.extend_from_slice(t.as_bytes());
                out.push(0);
            }
            Value::Int(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::Long(v) => out.extend_from_slice(&v.to_le_bytes()),
        }
    }
    out.push(0x08);
}

/// CRC-32 (IEEE), as Steam derives a shortcut's app id with it.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The app id Steam gives the shortcut: what its library images and its game page are named by.
pub fn app_id(name: &str, program: &Path) -> u32 {
    crc32(format!("\"{}\"{name}", program.display()).as_bytes()) | 0x8000_0000
}

fn text<'a>(row: &'a [(String, Value)], key: &str) -> Option<&'a str> {
    row.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).and_then(|(_, v)| if let Value::Text(t) = v { Some(t.as_str()) } else { None })
}

/// Whether two programs in the file are the same: Windows' paths are the same in any case.
fn same_program(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// `key` in the row set to `value`, found in any case as Steam writes some keys in lower case.
fn set(row: &mut Vec<(String, Value)>, key: &str, value: Value) {
    match row.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
        Some((_, v)) => *v = value,
        None => row.push((key.to_string(), value)),
    }
}

/// The file's text with the shortcut added, or the one for the same program updated (any more
/// for it taken out).
fn with_shortcut(file: &[u8], name: &str, program: &Path, start_dir: &Path, icon: &Path) -> Result<Vec<u8>, String> {
    let mut rows: Vec<Vec<(String, Value)>> = Vec::new();
    if !file.is_empty() {
        let (root, _) = read_map(file, 0, 0)?;
        for (key, value) in root {
            match (key.as_str(), value) {
                ("shortcuts", Value::Map(list)) => {
                    for (_, row) in list {
                        let Value::Map(row) = row else { return Err("a shortcut in the file is not one Steam wrote".into()) };
                        rows.push(row);
                    }
                }
                _ => return Err("the shortcuts file holds something other than shortcuts".into()),
            }
        }
    }
    let quoted = format!("\"{}\"", program.display());
    let ours = |row: &Vec<(String, Value)>| text(row, "Exe").is_some_and(|exe| same_program(exe, &quoted));
    let id = app_id(name, program);
    let s = |v: &str| Value::Text(v.to_string());
    if let Some(at) = rows.iter().position(ours) {
        let mut row = rows.remove(at);
        rows.retain(|row| !ours(row));
        set(&mut row, "appid", Value::Int(id as i32));
        set(&mut row, "AppName", s(name));
        set(&mut row, "Exe", Value::Text(quoted));
        set(&mut row, "StartDir", Value::Text(format!("\"{}\"", start_dir.display())));
        set(&mut row, "icon", Value::Text(icon.display().to_string()));
        rows.insert(at.min(rows.len()), row);
    } else {
        rows.push(vec![
        ("appid".into(), Value::Int(id as i32)),
        ("AppName".into(), s(name)),
        ("Exe".into(), Value::Text(quoted)),
        ("StartDir".into(), Value::Text(format!("\"{}\"", start_dir.display()))),
        ("icon".into(), Value::Text(icon.display().to_string())),
        ("ShortcutPath".into(), s("")),
        ("LaunchOptions".into(), s("")),
        ("IsHidden".into(), Value::Int(0)),
        ("AllowDesktopConfig".into(), Value::Int(1)),
        ("AllowOverlay".into(), Value::Int(1)),
        ("OpenVR".into(), Value::Int(0)),
        ("Devkit".into(), Value::Int(0)),
        ("DevkitGameID".into(), s("")),
        ("DevkitOverrideAppID".into(), Value::Int(0)),
        ("LastPlayTime".into(), Value::Int(0)),
        ("FlatpakAppID".into(), s("")),
        ("tags".into(), Value::Map(Vec::new())),
        ]);
    }
    let list: Vec<(String, Value)> = rows.into_iter().enumerate().map(|(i, row)| (i.to_string(), Value::Map(row))).collect();
    let mut out = Vec::new();
    write_map(&[("shortcuts".into(), Value::Map(list))], &mut out);
    Ok(out)
}

/// The folder Steam's registry key names (`HKCU\Software\Valve\Steam`, `SteamPath`), read
/// through the registry itself: `reg query` writes in the console's code page, which mangles a
/// folder named with letters outside it.
#[cfg(windows)]
fn registry_steam_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(r"Software\Valve\Steam"), wide("SteamPath"));
    let mut path = vec![0u16; 32768];
    let mut bytes = (path.len() * 2) as u32;
    // SAFETY: the key's and the value's names end in a 0; the buffer is `bytes` long and the call
    // writes no more than that, then says in `bytes` how much it wrote, its 0 included.
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), path.as_mut_ptr().cast(), &mut bytes) };
    if status != 0 {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1).min(path.len());
    let path = String::from_utf16(&path[..len]).ok()?;
    (!path.trim().is_empty()).then(|| PathBuf::from(path.trim()))
}

/// Steam's folders: on Windows the one its registry key names, elsewhere the usual places, each
/// once though one may be a link to another. Not the Flatpak's: its sandbox cannot see or start
/// a launcher in the home folder.
fn steam_dirs() -> Vec<PathBuf> {
    #[cfg(windows)]
    let candidates: Vec<PathBuf> = registry_steam_path().into_iter().collect();
    #[cfg(not(windows))]
    let candidates: Vec<PathBuf> = match std::env::var_os("HOME") {
        Some(home) => [".steam/steam", ".local/share/Steam"].iter().map(|d| Path::new(&home).join(d)).collect(),
        None => Vec::new(),
    };
    let mut dirs: Vec<PathBuf> = Vec::new();
    for dir in candidates.into_iter().filter(|d| d.join("userdata").is_dir()) {
        let dir = dir.canonicalize().unwrap_or(dir);
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Whether Steam is there to add to. Not on macOS, where the launcher is an app and the setup
/// does not offer it.
pub fn found() -> bool {
    !cfg!(target_os = "macos") && !steam_dirs().is_empty()
}

/// Whether the process with this name and command line, as Linux tells them, is Steam or the
/// script that starts it. One that cannot be read may be.
#[cfg_attr(windows, allow(dead_code))] // called on the others
fn is_steam(comm: Option<&str>, cmdline: Option<&[u8]>) -> bool {
    let (Some(comm), Some(cmdline)) = (comm, cmdline) else { return true };
    comm.contains("steam") || String::from_utf8_lossy(cmdline).contains("steam")
}

/// Whether Steam is running. On Windows its registry names its process, elsewhere
/// `~/.steam/steam.pid` does: that process is still there, and is Steam's (the number stays after
/// a crash, and another program may have it by then).
fn running() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
        let Ok(out) = crate::build::command("reg").args(["query", r"HKCU\Software\Valve\Steam\ActiveProcess", "/v", "pid"]).output() else { return false };
        let text = String::from_utf8_lossy(&out.stdout);
        let pid = text
            .lines()
            .find(|l| l.trim_start().starts_with("pid"))
            .and_then(|l| l.split("REG_DWORD").nth(1))
            .and_then(|v| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok())
            .unwrap_or(0);
        if pid == 0 {
            return false;
        }
        // SAFETY: the handle is checked before use and closed after.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut code = 0u32;
            let alive = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32;
            let mut path = [0u16; 1024];
            let mut length = path.len() as u32;
            let named = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0;
            CloseHandle(process);
            let path = String::from_utf16_lossy(&path[..(length as usize).min(path.len())]);
            alive && (!named || path.rsplit('\\').next().is_some_and(|name| name.eq_ignore_ascii_case("steam.exe")))
        }
    }
    #[cfg(not(windows))]
    {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return false };
        let Some(pid) = std::fs::read_to_string(home.join(".steam/steam.pid")).ok().and_then(|text| text.trim().parse::<u32>().ok()) else { return false };
        let process = Path::new("/proc").join(pid.to_string());
        // (A thread's number opens there too: its process has another.)
        let a_thread = std::fs::read_to_string(process.join("status"))
            .is_ok_and(|status| status.lines().find_map(|line| line.strip_prefix("Tgid:")).is_some_and(|of| of.trim() != pid.to_string()));
        process.is_dir() && !a_thread && is_steam(std::fs::read_to_string(process.join("comm")).ok().as_deref(), std::fs::read(process.join("cmdline")).ok().as_deref())
    }
}

/// The built launcher of the checkout at `root` added to Steam: what to tell the player.
pub fn add_launcher(root: &Path) -> Result<String, String> {
    add_launcher_mode(root, false)
}

pub fn add_launcher_mode(root: &Path, native: bool) -> Result<String, String> {
    if cfg!(target_os = "macos") {
        return Err("adding to Steam is for Windows and Linux; on macOS add FaceShip.app in Steam's \"Add a Non-Steam Game\"".into());
    }
    let release = root.join("target").join("release");
    let launcher = release.join(format!("sb4-launcher{}", std::env::consts::EXE_SUFFIX));
    if !launcher.is_file() {
        return Err(format!("{} is not built yet: run `sb4 build` first", launcher.display()));
    }
    if running() {
        return Err(RUNNING.into());
    }
    // Steam takes a Windows program's own icon; on Linux it needs a picture, the PNG `sb4 build`
    // puts beside the launcher.
    let png = release.join("sb4-launcher.png");
    let icon = if cfg!(windows) || !png.is_file() { launcher.clone() } else { png };
    let updated = if native {
        if !cfg!(target_os = "linux") {
            return Err("--native is for SteamOS and Linux only".into());
        }
        let wrapper = root.join("tools/steam-native.sh");
        if !wrapper.is_file() {
            return Err(format!("{} is missing", wrapper.display()));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut mode = std::fs::metadata(&wrapper).map_err(|e| e.to_string())?.permissions();
            if mode.mode() & 0o100 == 0 {
                mode.set_mode(mode.mode() | 0o100);
                std::fs::set_permissions(&wrapper, mode).map_err(|e| e.to_string())?;
            }
        }
        add("Cosmic Co-op (Native)", &wrapper, &icon)?
    } else {
        add(NAME, &launcher, &icon)?
    };
    Ok(format!("{NAME} added to Steam as a non-Steam game, for {updated} Steam user(s): Steam shows it when it starts"))
}

/// What [`add_launcher`] says when Steam is running; who called it says how to try again.
pub const RUNNING: &str = "Steam is running, and it writes its own list of non-Steam games over the file: close Steam (Steam > Exit)";

/// The name the game has in Steam's library.
pub const NAME: &str = "Cosmic Co-op";

/// Adds the shortcut for every Steam user on this PC, in every Steam folder. Says how many were
/// updated.
fn add(name: &str, program: &Path, icon: &Path) -> Result<usize, String> {
    let steams = steam_dirs();
    if steams.is_empty() {
        return Err("Steam was not found on this PC".into());
    }
    let mut users: Vec<PathBuf> = Vec::new();
    for steam in &steams {
        let Ok(entries) = std::fs::read_dir(steam.join("userdata")) else { continue };
        users.extend(
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n != "0" && n.bytes().all(|b| b.is_ascii_digit()))),
        );
    }
    if users.is_empty() {
        return Err("Steam has no user on this PC yet: sign in to Steam once, then try again".into());
    }
    let start_dir = program.parent().unwrap_or(Path::new("."));
    let mut updated = 0;
    let mut first_error = None;
    for user in &users {
        let vdf = user.join("config").join("shortcuts.vdf");
        let result = (|| {
            std::fs::create_dir_all(user.join("config")).map_err(|e| e.to_string())?;
            // No file yet is no shortcuts yet; a file that cannot be read is left alone.
            let old = match std::fs::read(&vdf) {
                Ok(old) => old,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) => return Err(e.to_string()),
            };
            let new = with_shortcut(&old, name, program, start_dir, icon)?;
            // The copy is of the file as it was before this was ever run.
            if !old.is_empty() && !vdf.with_extension("vdf.bak").exists() {
                std::fs::write(vdf.with_extension("vdf.bak"), &old).map_err(|e| format!("its copy: {e}"))?;
            }
            // Written beside it and moved over: never a half-written file, which Steam would read
            // as no shortcuts at all.
            let part = vdf.with_extension("vdf.part");
            std::fs::write(&part, new).and_then(|()| std::fs::rename(&part, &vdf)).map_err(|e| {
                let _ = std::fs::remove_file(&part);
                e.to_string()
            })
        })();
        match result {
            Ok(()) => updated += 1,
            Err(e) => {
                first_error.get_or_insert(format!("{}: {e}", vdf.display()));
            }
        }
    }
    match (updated, first_error) {
        (0, Some(e)) => Err(e),
        (_, Some(e)) => {
            println!("note: {e}");
            Ok(updated)
        }
        _ => Ok(updated),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_is_ieee() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_shortcut_is_added_once_and_read_back() {
        let program = Path::new("/home/p/Cosmic Co-op/target/release/sb4-launcher");
        let icon = Path::new("/home/p/Cosmic Co-op/target/release/sb4-launcher.png");
        let first = with_shortcut(&[], "Cosmic Co-op", program, program.parent().unwrap(), icon).unwrap();
        // Again over the file: replaced, not doubled.
        let second = with_shortcut(&first, "Cosmic Co-op", program, program.parent().unwrap(), icon).unwrap();
        assert_eq!(first, second);
        let (root, end) = read_map(&second, 0, 0).unwrap();
        assert_eq!(end, second.len());
        let Value::Map(list) = &root[0].1 else { panic!() };
        assert_eq!(list.len(), 1);
        let Value::Map(row) = &list[0].1 else { panic!() };
        assert_eq!(text(row, "Exe"), Some("\"/home/p/Cosmic Co-op/target/release/sb4-launcher\""));
        assert_eq!(text(row, "icon"), Some("/home/p/Cosmic Co-op/target/release/sb4-launcher.png"));
        assert!(row.contains(&("appid".into(), Value::Int(app_id("Cosmic Co-op", program) as i32))));
    }

    #[test]
    fn other_shortcuts_stay() {
        let mut other = Vec::new();
        let row = vec![("AppName".into(), Value::Text("Other".into())), ("Exe".into(), Value::Text("\"/usr/bin/other\"".into())), ("LastPlayTime".into(), Value::Int(5))];
        write_map(&[("shortcuts".into(), Value::Map(vec![("0".into(), Value::Map(row))]))], &mut other);
        let program = Path::new("/x/sb4-launcher");
        let added = with_shortcut(&other, "Cosmic Co-op", program, Path::new("/x"), program).unwrap();
        let (root, _) = read_map(&added, 0, 0).unwrap();
        let Value::Map(list) = &root[0].1 else { panic!() };
        assert_eq!(list.len(), 2);
        assert!(matches!(&list[0].1, Value::Map(r) if text(r, "AppName") == Some("Other")));
    }

    #[test]
    fn an_entry_made_before_keeps_what_the_player_set() {
        let program = Path::new("/x/sb4-launcher");
        let mut before = Vec::new();
        // As Steam writes it: some keys in lower case, launch options and a collection set.
        let row = vec![
            ("appid".into(), Value::Int(-7)),
            ("appname".into(), Value::Text("Old name".into())),
            ("exe".into(), Value::Text("\"/x/sb4-launcher\"".into())),
            ("LaunchOptions".into(), Value::Text("--fullscreen".into())),
            ("tags".into(), Value::Map(vec![("0".into(), Value::Text("favorite".into()))])),
        ];
        write_map(&[("shortcuts".into(), Value::Map(vec![("0".into(), Value::Map(row))]))], &mut before);
        let after = with_shortcut(&before, "Cosmic Co-op", program, Path::new("/x"), program).unwrap();
        let (root, _) = read_map(&after, 0, 0).unwrap();
        let Value::Map(list) = &root[0].1 else { panic!() };
        assert_eq!(list.len(), 1);
        let Value::Map(row) = &list[0].1 else { panic!() };
        assert_eq!(text(row, "AppName"), Some("Cosmic Co-op"));
        assert_eq!(text(row, "LaunchOptions"), Some("--fullscreen"));
        assert!(row.contains(&("tags".into(), Value::Map(vec![("0".into(), Value::Text("favorite".into()))]))));
        assert!(row.contains(&("appid".into(), Value::Int(app_id("Cosmic Co-op", program) as i32))));
    }

    #[test]
    fn text_that_is_not_utf8_is_left_alone() {
        let file = b"\x00shortcuts\x00\x000\x00\x01Exe\x00C:\\Se\xf1or\\x.exe\x00\x08\x08\x08";
        assert!(with_shortcut(file, "Cosmic Co-op", Path::new("/x"), Path::new("/"), Path::new("/x")).is_err());
    }

    #[test]
    fn a_damaged_file_is_left_alone() {
        assert!(with_shortcut(b"\x00shortcuts\x00\x00", "Cosmic Co-op", Path::new("/x"), Path::new("/"), Path::new("/x")).is_err());
        assert!(with_shortcut(&[0; 64 << 10], "Cosmic Co-op", Path::new("/x"), Path::new("/"), Path::new("/x")).is_err());
    }

    #[test]
    fn a_number_left_by_a_steam_that_is_gone_is_another_programs() {
        let is = |comm: Option<&str>, cmdline: Option<&[u8]>| is_steam(comm, cmdline);
        assert!(is(Some("steam\n"), Some(b"/home/p/.steam/ubuntu12_32/steam\0")));
        assert!(is(Some("bash\n"), Some(b"bash\0/home/p/.steam/steam/steam.sh\0")), "the script that starts it");
        assert!(!is(Some("kworker/3:1\n"), Some(b"")));
        assert!(!is(Some("firefox\n"), Some(b"/usr/lib/firefox/firefox\0")));
        // What cannot be read may be Steam: adding to its file while it runs would be lost.
        assert!(is(None, Some(b"/usr/lib/firefox/firefox\0")) && is(Some("firefox"), None));
    }
}
