//! Files a mod adds that the disc does not have: the game finds a file only through the disc's
//! file table, so the table gets an entry for each.

use std::path::{Path, PathBuf};

use crate::{Fst, Result};

/// A folder of the table, or a file with its offset word and size.
enum Node {
    Folder(Vec<u8>, Vec<Node>),
    File(Vec<u8>, [u8; 8]),
}

fn word(table: &[u8], at: usize) -> usize {
    u32::from_be_bytes(table[at..at + 4].try_into().unwrap()) as usize
}

/// The entries from `at` to `end`, which [`Fst::parse`] has found to be sound.
fn read(table: &[u8], names: usize, mut at: usize, end: usize) -> Vec<Node> {
    let mut nodes = Vec::new();
    while at < end {
        let entry = &table[at * 12..at * 12 + 12];
        let name: Vec<u8> = table[names + (word(entry, 0) & 0x00FF_FFFF)..].iter().copied().take_while(|&c| c != 0).collect();
        if entry[0] != 0 {
            let next = word(entry, 8);
            nodes.push(Node::Folder(name, read(table, names, at + 1, next)));
            at = next;
        } else {
            nodes.push(Node::File(name, entry[4..12].try_into().unwrap()));
            at += 1;
        }
    }
    nodes
}

fn push_entry(entries: &mut Vec<u8>, kind: u32, name: usize, rest: [u8; 8]) {
    entries.extend_from_slice(&(kind << 24 | name as u32).to_be_bytes());
    entries.extend_from_slice(&rest);
}

fn write(nodes: &[Node], parent: u32, entries: &mut Vec<u8>, names: &mut Vec<u8>) {
    for node in nodes {
        let name_at = names.len();
        let (Node::Folder(name, _) | Node::File(name, _)) = node;
        names.extend_from_slice(name);
        names.push(0);
        match node {
            Node::File(_, place) => push_entry(entries, 0, name_at, *place),
            Node::Folder(_, inside) => {
                let own = (entries.len() / 12) as u32;
                push_entry(entries, 1, name_at, [0; 8]);
                write(inside, own, entries, names);
                let next = (entries.len() / 12) as u32;
                let at = own as usize * 12;
                entries[at + 4..at + 8].copy_from_slice(&parent.to_be_bytes());
                entries[at + 8..at + 12].copy_from_slice(&next.to_be_bytes());
            }
        }
    }
}

/// Puts the files of `folder` the table lacks into `nodes`. Folders the disc does not have are
/// the mod's own business (its icons, its voices) and stay out.
fn add(folder: &Path, nodes: &mut Vec<Node>, top: bool) -> bool {
    let Ok(listing) = std::fs::read_dir(folder) else { return false };
    let mut paths: Vec<PathBuf> = listing.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    let mut any = false;
    for path in paths {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
        let same = |other: &[u8]| other.eq_ignore_ascii_case(name.as_bytes());
        if path.is_dir() {
            let inside = nodes.iter_mut().find_map(|node| match node {
                Node::Folder(other, inside) if same(other) => Some(inside),
                _ => None,
            });
            any |= inside.is_some_and(|inside| add(&path, inside, false));
        } else if !top && name.is_ascii() && !nodes.iter().any(|node| matches!(node, Node::File(other, _) if same(other))) {
            nodes.push(Node::File(name.as_bytes().to_vec(), [0; 8]));
            any = true;
        }
    }
    any
}

/// `table` with an entry (of no size yet) for each file in `roots` the disc does not have.
pub fn with_added(table: Vec<u8>, roots: &[PathBuf]) -> Result<Vec<u8>> {
    Fst::parse(&table)?;
    let total = word(&table, 8);
    let mut nodes = read(&table, total * 12, 1, total);
    let mut any = false;
    for root in roots {
        any |= add(root, &mut nodes, true);
    }
    if !any {
        return Ok(table);
    }
    let mut entries = table[..12].to_vec();
    let mut names = vec![0];
    write(&nodes, 0, &mut entries, &mut names);
    let count = (entries.len() / 12) as u32;
    entries[8..12].copy_from_slice(&count.to_be_bytes());
    entries.extend_from_slice(&names);
    Ok(entries)
}
