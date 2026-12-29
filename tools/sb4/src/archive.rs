//! Reading the archives the build's downloads come in, with no program of the system's: a tar
//! stream (Zig's toolchain, MoltenVK's release), a Debian package (SDL 3 on Linux), and xz
//! around either. A SteamOS or a minimal system may have no `tar`, `xz` or `ar` to run, and the
//! setup must not need them.
//!
//! (The tar reader itself is [`sb4_kits::tar`], which the launcher uses too.)
//!
//! Everything taken out of an archive is checked first: a name that leaves the folder it goes in
//! (`..`, an absolute path), a link that points out of it, and a file or an archive that is far
//! larger than any this build downloads are refused, so that a bad archive cannot write elsewhere
//! or fill the drive.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub use sb4_kits::tar::{Kind, inside, invalid, walk};
#[cfg(test)]
use sb4_kits::tar::padding;

/// Whether a link at `from` (a path inside the folder) pointing at `target` stays inside it.
pub fn link_stays_inside(from: &Path, target: &str) -> bool {
    if target.starts_with('/') || target.contains('\\') || (cfg!(windows) && target.contains(':')) {
        return false;
    }
    let mut depth = from.components().count() as i64 - 1;
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => depth -= 1,
            _ => depth += 1,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

/// What is unpacked of one archive.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Unpacked {
    pub files: usize,
    pub bytes: u64,
}

/// The most one file may be, and one archive in all: far above what the build downloads, so that
/// a damaged or hostile archive cannot fill a drive.
const MAX_FILE: u64 = 1 << 30;
const MAX_TOTAL: u64 = 3 << 30;

/// Unpacks a tar stream into `dest`, leaving the first `strip` folders of each name off and
/// taking only the entries `wanted` says yes to (it is given the name as it is inside `dest`).
pub fn unpack_tar<R: Read>(reader: R, dest: &Path, strip: usize, wanted: &dyn Fn(&str) -> bool) -> Result<Unpacked, String> {
    let mut done = Unpacked::default();
    let mut links: Vec<(PathBuf, String)> = Vec::new();
    let mut hard: Vec<(PathBuf, PathBuf)> = Vec::new();
    walk(reader, |entry, data| {
        let Some(relative) = inside(&entry.path, strip).map_err(invalid)? else { return Ok(()) };
        if !wanted(&relative.to_string_lossy().replace('\\', "/")) {
            return Ok(());
        }
        let target = dest.join(&relative);
        match entry.kind {
            Kind::Dir => std::fs::create_dir_all(&target)?,
            Kind::File => {
                if entry.size > MAX_FILE || done.bytes + entry.size > MAX_TOTAL {
                    return Err(invalid("the archive holds far more than expected: it was not unpacked"));
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = std::fs::File::create(&target)?;
                let copied = io::copy(data, &mut file)?;
                drop(file);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let mode = if entry.mode & 0o111 != 0 { 0o755 } else { 0o644 };
                    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))?;
                }
                done.files += 1;
                done.bytes += copied;
            }
            Kind::Symlink => {
                if !link_stays_inside(&relative, &entry.link) {
                    return Err(invalid(format!("the archive has a link {:?} that points out of its folder: it was not unpacked", entry.path)));
                }
                links.push((target, entry.link.clone()));
            }
            Kind::Hardlink => {
                let Some(source) = inside(&entry.link, strip).map_err(invalid)? else { return Ok(()) };
                hard.push((target, dest.join(source)));
            }
            Kind::Other => {}
        }
        Ok(())
    })
    .map_err(|e| e.to_string())?;
    // Links last: what they point at is there by then.
    for (to, from) in hard {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("the archive has a link {} to {}, which could not be copied ({e}): it was not unpacked", to.strip_prefix(dest).unwrap_or(&to).display(), from.strip_prefix(dest).unwrap_or(&from).display()))?;
        done.files += 1;
    }
    for (at, target) in links {
        if let Some(parent) = at.parent() {
            // A link made a moment ago may stand in the way of this one: where it points was
            // judged from its name, and this link would be made at the place it leads to.
            if parent.ancestors().take_while(|dir| *dir != dest && dir.starts_with(dest)).any(|dir| dir.symlink_metadata().is_ok_and(|meta| meta.file_type().is_symlink())) {
                return Err(format!("the archive has a link {:?} below another link: it was not unpacked", at.strip_prefix(dest).unwrap_or(&at)));
            }
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let _ = std::fs::remove_file(&at);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &at).map_err(|e| format!("{}: {e}", at.display()))?;
        // (Only the Linux and macOS programs unpack archives with links; on another system they
        // are left out.)
        #[cfg(not(unix))]
        let _ = (at, target);
    }
    Ok(done)
}

/// The members of a Debian package (an `ar` archive), each given with its data: those `wanted`
/// says yes to by name.
pub fn ar_member(package: &[u8], wanted: &dyn Fn(&str) -> bool) -> Result<Option<(String, Vec<u8>)>, String> {
    let (magic, mut rest) = package.split_at_checked(8).ok_or("this is not a Debian package")?;
    if magic != b"!<arch>\n" {
        return Err("this is not a Debian package (an ar archive)".into());
    }
    while rest.len() >= 60 {
        let (header, after) = rest.split_at(60);
        let name = String::from_utf8_lossy(&header[..16]).trim_end_matches([' ', '/']).to_string();
        let size: usize = String::from_utf8_lossy(&header[48..58]).trim().parse().map_err(|_| "the Debian package has a damaged header")?;
        if size > after.len() {
            return Err("the Debian package ends in the middle of a part (a download that stopped short?)".into());
        }
        if wanted(&name) {
            return Ok(Some((name, after[..size].to_vec())));
        }
        rest = &after[(size + size % 2).min(after.len())..];
    }
    Ok(None)
}

/// Decompresses `bytes` as the part's name says (`.xz`, or none).
pub fn decompress(name: &str, bytes: Vec<u8>) -> Result<Box<dyn Read>, String> {
    if name.ends_with(".xz") {
        Ok(Box::new(liblzma::read::XzDecoder::new(io::Cursor::new(bytes))))
    } else if name.ends_with(".tar") {
        Ok(Box::new(io::Cursor::new(bytes)))
    } else {
        Err(format!("the Debian package's {name} is packed in a way this program does not read (only xz)"))
    }
}

/// SHA-256 of a file, streamed, as lowercase hexadecimal.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    use sha2::{Digest, Sha256};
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn octal(value: u64, width: usize) -> Vec<u8> {
        format!("{value:0w$o}\0", w = width - 1).into_bytes()
    }

    /// One tar entry as `tar` writes it: ustar header, data, padding.
    pub(crate) fn entry(name: &str, kind: u8, data: &[u8], link: &str, mode: u64) -> Vec<u8> {
        let mut header = vec![0u8; 512];
        let (prefix, short) = if name.len() > 100 {
            let cut = name[..name.len().min(155)].rfind('/').expect("a long name has a folder");
            (&name[..cut], &name[cut + 1..])
        } else {
            ("", name)
        };
        header[..short.len()].copy_from_slice(short.as_bytes());
        header[100..108].copy_from_slice(&octal(mode, 8));
        header[124..136].copy_from_slice(&octal(data.len() as u64, 12));
        header[156] = kind;
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header[257..263].copy_from_slice(b"ustar\0");
        header[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        header[148..156].copy_from_slice(b"        ");
        let sum: u64 = header.iter().map(|b| u64::from(*b)).sum();
        header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        let mut out = header;
        out.extend_from_slice(data);
        out.resize(out.len() + padding(data.len() as u64) as usize, 0);
        out
    }

    pub(crate) fn archive(entries: &[Vec<u8>]) -> Vec<u8> {
        let mut out: Vec<u8> = entries.concat();
        out.extend_from_slice(&[0u8; 1024]);
        out
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sb4-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_tar_is_unpacked_without_its_first_folder_and_with_what_is_wanted_only() {
        let long = format!("top/{}/file.txt", "deeper/".repeat(20).trim_end_matches('/'));
        let tar = archive(&[
            entry("top/", b'5', b"", "", 0o755),
            entry("top/zig", b'0', b"binary", "", 0o755),
            entry("top/lib/readme.txt", b'0', &vec![7u8; 700], "", 0o644),
            entry("top/doc/skipped.txt", b'0', b"no", "", 0o644),
            entry(&long, b'0', b"long", "", 0o644),
        ]);
        let to = dir("unpack");
        let done = unpack_tar(&tar[..], &to, 1, &|name| !name.starts_with("doc/")).unwrap();
        assert_eq!(done.files, 3);
        assert_eq!(std::fs::read(to.join("zig")).unwrap(), b"binary");
        assert_eq!(std::fs::read(to.join("lib").join("readme.txt")).unwrap().len(), 700);
        assert!(!to.join("doc").exists());
        assert_eq!(std::fs::read(to.join(long.strip_prefix("top/").unwrap())).unwrap(), b"long");
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn gnu_long_names_and_pax_paths_are_read() {
        let name = format!("top/{}", "x".repeat(150));
        let mut gnu = entry("././@LongLink", b'L', format!("{name}\0").as_bytes(), "", 0);
        gnu.extend(entry("truncated", b'0', b"gnu", "", 0o644));
        let pax_record = {
            let body = format!(" path={name}\n");
            let length = (1..6).map(|digits| body.len() + digits).find(|total| total.to_string().len() == total - body.len()).unwrap();
            format!("{length}{body}")
        };
        let mut pax = entry("PaxHeader", b'x', pax_record.as_bytes(), "", 0);
        pax.extend(entry("short", b'0', b"pax", "", 0o644));
        let mut seen = Vec::new();
        walk(&archive(&[gnu, pax])[..], |entry, data| {
            let mut text = String::new();
            data.read_to_string(&mut text)?;
            seen.push((entry.path.clone(), text));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [(name.clone(), "gnu".to_string()), (name, "pax".to_string())]);
    }

    #[test]
    fn a_name_that_leaves_the_folder_is_refused() {
        assert!(inside("../evil", 0).is_err());
        assert!(inside("top/../../evil", 1).is_err());
        assert!(inside("/etc/passwd", 0).is_err());
        assert_eq!(inside("C:/x", 0).is_err(), cfg!(windows));
        assert_eq!(inside("top", 1).unwrap(), None);
        assert_eq!(inside("top/./a//b", 1).unwrap(), Some(PathBuf::from("a").join("b")));
        let tar = archive(&[entry("../escape.txt", b'0', b"x", "", 0o644)]);
        let to = dir("escape");
        assert!(unpack_tar(&tar[..], &to, 0, &|_| true).is_err());
        assert!(!to.parent().unwrap().join("escape.txt").exists());
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn a_link_may_point_within_the_folder_only() {
        assert!(link_stays_inside(Path::new("lib/libc.so"), "libc.so.6"));
        assert!(link_stays_inside(Path::new("lib/x/libc.so"), "../libc.so.6"));
        assert!(!link_stays_inside(Path::new("lib/libc.so"), "../../outside"));
        assert!(!link_stays_inside(Path::new("lib/libc.so"), "/etc/passwd"));
        let tar = archive(&[entry("link", b'2', b"", "../../out", 0o777)]);
        assert!(unpack_tar(&tar[..], &dir("link"), 0, &|_| true).is_err());
    }


    #[test]
    fn the_data_of_an_entry_that_is_not_extracted_is_skipped_so_the_next_header_is_found() {
        // GNU's sparse file (type S) keeps its data blocks after the header, as a file does.
        let tar = archive(&[entry("sparse", b'S', &vec![9u8; 700], "", 0o644), entry("after", b'0', b"next", "", 0o644)]);
        let mut seen = Vec::new();
        walk(&tar[..], |entry, data| {
            let mut bytes = Vec::new();
            data.read_to_end(&mut bytes)?;
            seen.push((entry.path.clone(), entry.kind, bytes.len()));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [("sparse".to_string(), Kind::Other, 700), ("after".to_string(), Kind::File, 4)]);
        let to = dir("sparse");
        assert_eq!(unpack_tar(&tar[..], &to, 0, &|_| true).unwrap().files, 1);
        assert!(!to.join("sparse").exists() && to.join("after").is_file());
        let _ = std::fs::remove_dir_all(&to);
    }

    #[test]
    fn a_hard_link_is_a_copy_of_the_file_it_names_and_a_missing_one_is_said() {
        let tar = archive(&[entry("top/a/real", b'0', b"data", "", 0o755), entry("top/b/again", b'1', b"", "top/a/real", 0o755)]);
        let to = dir("hard");
        let done = unpack_tar(&tar[..], &to, 1, &|_| true).unwrap();
        assert_eq!((done.files, std::fs::read(to.join("b").join("again")).unwrap()), (2, b"data".to_vec()));
        let missing = archive(&[entry("b/again", b'1', b"", "a/nothing", 0o644)]);
        assert!(unpack_tar(&missing[..], &dir("hard-missing"), 0, &|_| true).unwrap_err().contains("nothing"));
        let out = archive(&[entry("b/again", b'1', b"", "../outside", 0o644)]);
        assert!(unpack_tar(&out[..], &dir("hard-out"), 0, &|_| true).is_err());
        let _ = std::fs::remove_dir_all(&to);
    }

    #[cfg(unix)]
    #[test]
    fn program_files_are_executable_and_nothing_else_is_and_no_setuid_bit_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let tar = archive(&[entry("zig", b'0', b"x", "", 0o4755), entry("lib.a", b'0', b"x", "", 0o664), entry("script", b'0', b"x", "", 0o700)]);
        let to = dir("modes");
        unpack_tar(&tar[..], &to, 0, &|_| true).unwrap();
        let mode = |name: &str| std::fs::metadata(to.join(name)).unwrap().permissions().mode() & 0o7777;
        assert_eq!((mode("zig"), mode("lib.a"), mode("script")), (0o755, 0o644, 0o755));
        let _ = std::fs::remove_dir_all(&to);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_below_another_link_is_refused_though_each_looks_harmless_by_its_name() {
        // `d/x` leads to the folder itself, so `d/x/y/z` is really made at `y/z`, one level higher
        // than its name says, and `../../..` from there leaves the folder.
        let tar = archive(&[entry("d/x", b'2', b"", "..", 0o777), entry("d/x/y/z", b'2', b"", "../../..", 0o777)]);
        let to = dir("chain");
        let err = unpack_tar(&tar[..], &to, 0, &|_| true).unwrap_err();
        assert!(err.contains("below another link"), "{err}");
        // A link to a folder beside the file is made.
        let fine = archive(&[entry("lib/libc.so.6", b'0', b"c", "", 0o644), entry("lib/libc.so", b'2', b"", "libc.so.6", 0o777)]);
        let ok = dir("chain-ok");
        unpack_tar(&fine[..], &ok, 0, &|_| true).unwrap();
        assert_eq!(std::fs::read(ok.join("lib").join("libc.so")).unwrap(), b"c");
        let _ = (std::fs::remove_dir_all(&to), std::fs::remove_dir_all(&ok));
    }
    #[test]
    fn a_damaged_or_short_archive_says_so() {
        let mut tar = archive(&[entry("a", b'0', b"data", "", 0o644)]);
        tar[10] ^= 0xff;
        assert!(walk(&tar[..], |_, _| Ok(())).unwrap_err().to_string().contains("not a tar"));
        let whole = archive(&[entry("a", b'0', &vec![1u8; 2000], "", 0o644)]);
        let err = walk(&whole[..1000], |_, data| io::copy(data, &mut io::sink()).map(|_| ())).unwrap_err();
        assert!(err.to_string().contains("stopped short"), "{err}");
    }

    #[test]
    fn a_debian_package_gives_its_data_part_and_xz_is_read() {
        use std::io::Write;
        let tar = archive(&[entry("./usr/lib/libSDL3.so.0.2.10", b'0', b"library", "", 0o644)]);
        let mut packed = Vec::new();
        let mut encoder = liblzma::write::XzEncoder::new(&mut packed, 1);
        encoder.write_all(&tar).unwrap();
        encoder.finish().unwrap();
        let member = |name: &str, data: &[u8]| {
            let mut out = format!("{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n", name, 0, 0, 0, "100644", data.len()).into_bytes();
            out.extend_from_slice(data);
            if data.len() % 2 == 1 {
                out.push(b'\n');
            }
            out
        };
        let mut deb = b"!<arch>\n".to_vec();
        deb.extend(member("debian-binary", b"2.0\n"));
        deb.extend(member("control.tar.xz", b"x"));
        deb.extend(member("data.tar.xz", &packed));
        let (name, data) = ar_member(&deb, &|n| n.starts_with("data.tar")).unwrap().unwrap();
        assert_eq!(name, "data.tar.xz");
        let mut seen = Vec::new();
        walk(decompress(&name, data).unwrap(), |entry, data| {
            let mut bytes = Vec::new();
            data.read_to_end(&mut bytes)?;
            seen.push((entry.path.clone(), bytes));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [("./usr/lib/libSDL3.so.0.2.10".to_string(), b"library".to_vec())]);
        assert!(ar_member(b"not a package at all", &|_| true).is_err());
        assert!(decompress("data.tar.zst", Vec::new()).is_err());
    }
}
