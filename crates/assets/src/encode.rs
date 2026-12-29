//! Writers for the containers this crate reads (Yaz0, RARC, U8), so the readers can be tested
//! against known data. The tools never write game files with them.

fn pad_to(out: &mut Vec<u8>, align: usize) {
    while out.len() % align != 0 {
        out.push(0);
    }
}

fn put_u16(out: &mut [u8], at: usize, v: u16) {
    out[at..at + 2].copy_from_slice(&v.to_be_bytes());
}

fn put_u32(out: &mut [u8], at: usize, v: u32) {
    out[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

// ---------------------------------------------------------------------------------------------
// Yaz0
// ---------------------------------------------------------------------------------------------

/// Compresses with a simple greedy matcher. Not as tight as the original tools, but valid.
pub fn yaz0_encode(input: &[u8]) -> Vec<u8> {
    let mut out = b"Yaz0".to_vec();
    out.extend_from_slice(&(input.len() as u32).to_be_bytes());
    out.extend_from_slice(&[0; 8]);

    // Most recent position of each 3-byte sequence, by hash.
    let mut last = vec![usize::MAX; 1 << 15];
    let hash = |i: usize| -> usize {
        (input[i] as usize * 0x9E5 ^ (input[i + 1] as usize) << 5 ^ (input[i + 2] as usize) << 10)
            & 0x7FFF
    };
    let mut pos = 0usize;
    while pos < input.len() {
        let code_at = out.len();
        out.push(0);
        let mut code = 0u8;
        for bit in 0..8 {
            if pos >= input.len() {
                break;
            }
            let mut best = 0usize;
            let mut best_at = 0usize;
            if pos + 3 <= input.len() {
                let candidate = last[hash(pos)];
                if candidate != usize::MAX && pos - candidate <= 0x1000 {
                    let max = (input.len() - pos).min(0x111);
                    let mut len = 0;
                    while len < max && input[candidate + len] == input[pos + len] {
                        len += 1;
                    }
                    if len >= 3 {
                        best = len;
                        best_at = candidate;
                    }
                }
            }
            let step = if best >= 3 {
                let distance = pos - best_at - 1;
                if best >= 0x12 {
                    out.push((distance >> 8) as u8);
                    out.push(distance as u8);
                    out.push((best - 0x12) as u8);
                } else {
                    out.push((((best - 2) << 4) | (distance >> 8)) as u8);
                    out.push(distance as u8);
                }
                best
            } else {
                code |= 0x80 >> bit;
                out.push(input[pos]);
                1
            };
            for i in pos..pos + step {
                if i + 3 <= input.len() {
                    last[hash(i)] = i;
                }
            }
            pos += step;
        }
        out[code_at] = code;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Archives
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Folder {
    name: String,
    files: Vec<(String, usize)>,
    folders: Vec<Folder>,
}

impl Folder {
    fn insert(&mut self, parts: &[&str], index: usize) {
        match parts {
            [] => {}
            [file] => self.files.push((file.to_string(), index)),
            [folder, rest @ ..] => {
                let at = match self.folders.iter().position(|f| f.name == *folder) {
                    Some(at) => at,
                    None => {
                        self.folders.push(Folder {
                            name: folder.to_string(),
                            ..Folder::default()
                        });
                        self.folders.len() - 1
                    }
                };
                self.folders[at].insert(rest, index);
            }
        }
    }
}

fn tree(files: &[(&str, Vec<u8>)]) -> Folder {
    let mut root = Folder::default();
    for (i, (path, _)) in files.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').collect();
        root.insert(&parts, i);
    }
    root
}

/// The name hash RARC and J3D name tables store next to each name.
pub fn rarc_hash(name: &str) -> u16 {
    name.bytes()
        .fold(0u16, |h, b| h.wrapping_mul(3).wrapping_add(b as u16))
}

/// Builds a RARC archive holding `files` (paths use `/`).
pub fn rarc_build(root_name: &str, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut root = tree(files);
    root.name = root_name.to_string();

    struct Node {
        name: String,
        first: usize,
        count: usize,
    }
    struct Entry {
        id: u16,
        name: String,
        flags: u32,
        value: u32,
        size: u32,
    }

    // File data, each file aligned to 32 bytes.
    let mut data = Vec::new();
    let mut data_offsets = Vec::new();
    for (_, bytes) in files {
        pad_to(&mut data, 32);
        data_offsets.push(data.len() as u32);
        data.extend_from_slice(bytes);
    }
    pad_to(&mut data, 32);

    // Number folders depth-first, so a folder's position in `order` is its node index.
    fn number<'a>(folder: &'a Folder, parent: usize, order: &mut Vec<(&'a Folder, usize)>) {
        let me = order.len();
        order.push((folder, parent));
        for child in &folder.folders {
            number(child, me, order);
        }
    }
    let mut order: Vec<(&Folder, usize)> = Vec::new();
    number(&root, usize::MAX, &mut order);
    let index_of = |folder: &Folder| -> usize {
        order
            .iter()
            .position(|(f, _)| std::ptr::eq(*f, folder))
            .unwrap()
    };

    let mut nodes = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    for (me, (folder, parent)) in order.iter().enumerate() {
        let first = entries.len();
        for (name, file) in &folder.files {
            entries.push(Entry {
                id: *file as u16,
                name: name.clone(),
                flags: 0x11,
                value: data_offsets[*file],
                size: files[*file].1.len() as u32,
            });
        }
        for child in &folder.folders {
            entries.push(Entry {
                id: 0xFFFF,
                name: child.name.clone(),
                flags: 0x02,
                value: index_of(child) as u32,
                size: 0x10,
            });
        }
        entries.push(Entry {
            id: 0xFFFF,
            name: ".".into(),
            flags: 0x02,
            value: me as u32,
            size: 0x10,
        });
        entries.push(Entry {
            id: 0xFFFF,
            name: "..".into(),
            flags: 0x02,
            value: if *parent == usize::MAX {
                0xFFFF_FFFF
            } else {
                *parent as u32
            },
            size: 0x10,
        });
        nodes.push(Node {
            name: folder.name.clone(),
            first,
            count: entries.len() - first,
        });
    }

    // String table: "." and ".." first, then every name once per use.
    let mut strings = b".\0..\0".to_vec();
    fn intern(name: &str, strings: &mut Vec<u8>) -> u32 {
        match name {
            "." => 0,
            ".." => 2,
            _ => {
                let at = strings.len() as u32;
                strings.extend_from_slice(name.as_bytes());
                strings.push(0);
                at
            }
        }
    }

    let mut node_bytes = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        let mut tag = if i == 0 { *b"ROOT" } else { *b"    " };
        if i != 0 {
            for (slot, ch) in tag.iter_mut().zip(node.name.bytes()) {
                *slot = ch.to_ascii_uppercase();
            }
        }
        node_bytes.extend_from_slice(&tag);
        node_bytes.extend_from_slice(&intern(&node.name, &mut strings).to_be_bytes());
        node_bytes.extend_from_slice(&rarc_hash(&node.name).to_be_bytes());
        node_bytes.extend_from_slice(&(node.count as u16).to_be_bytes());
        node_bytes.extend_from_slice(&(node.first as u32).to_be_bytes());
    }
    pad_to(&mut node_bytes, 32);

    let mut entry_bytes = Vec::new();
    for entry in &entries {
        let name_off = intern(&entry.name, &mut strings);
        entry_bytes.extend_from_slice(&entry.id.to_be_bytes());
        entry_bytes.extend_from_slice(&rarc_hash(&entry.name).to_be_bytes());
        entry_bytes.extend_from_slice(&((entry.flags << 24) | name_off).to_be_bytes());
        entry_bytes.extend_from_slice(&entry.value.to_be_bytes());
        entry_bytes.extend_from_slice(&entry.size.to_be_bytes());
        entry_bytes.extend_from_slice(&0u32.to_be_bytes());
    }
    pad_to(&mut entry_bytes, 32);
    pad_to(&mut strings, 32);

    // Offsets in the info block are relative to the end of the 0x20-byte header.
    let node_off = 0x20u32;
    let entry_off = node_off + node_bytes.len() as u32;
    let string_off = entry_off + entry_bytes.len() as u32;
    let data_off = string_off + strings.len() as u32;

    let mut out = vec![0u8; 0x40];
    out[..4].copy_from_slice(b"RARC");
    put_u32(&mut out, 0x08, 0x20);
    put_u32(&mut out, 0x0C, data_off);
    put_u32(&mut out, 0x10, data.len() as u32);
    put_u32(&mut out, 0x14, data.len() as u32);
    put_u32(&mut out, 0x20, nodes.len() as u32);
    put_u32(&mut out, 0x24, node_off);
    put_u32(&mut out, 0x28, entries.len() as u32);
    put_u32(&mut out, 0x2C, entry_off);
    put_u32(&mut out, 0x30, strings.len() as u32);
    put_u32(&mut out, 0x34, string_off);
    put_u16(&mut out, 0x38, files.len() as u16);
    out[0x3A] = 1;
    out.extend_from_slice(&node_bytes);
    out.extend_from_slice(&entry_bytes);
    out.extend_from_slice(&strings);
    out.extend_from_slice(&data);
    let total = out.len() as u32;
    put_u32(&mut out, 0x04, total);
    out
}

/// Builds a U8 archive holding `files` (paths use `/`).
pub fn u8_build(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let root = tree(files);

    // (is folder, name, file index or parent node, end node for folders)
    struct Node {
        folder: bool,
        name: String,
        value: usize,
        end: usize,
    }
    fn flatten(folder: &Folder, parent: usize, nodes: &mut Vec<Node>) {
        let me = nodes.len();
        nodes.push(Node {
            folder: true,
            name: folder.name.clone(),
            value: parent,
            end: 0,
        });
        for (name, file) in &folder.files {
            nodes.push(Node {
                folder: false,
                name: name.clone(),
                value: *file,
                end: 0,
            });
        }
        for child in &folder.folders {
            flatten(child, me, nodes);
        }
        nodes[me].end = nodes.len();
    }
    let mut nodes = Vec::new();
    flatten(&root, 0, &mut nodes);

    let mut strings = Vec::new();
    let mut name_offsets = Vec::new();
    for node in &nodes {
        name_offsets.push(strings.len() as u32);
        strings.extend_from_slice(node.name.as_bytes());
        strings.push(0);
    }

    let root_off = 0x20usize;
    let header_size = nodes.len() * 12 + strings.len();
    let mut data_start = root_off + header_size;
    data_start = data_start.div_ceil(32) * 32;

    let mut data = Vec::new();
    let mut offsets = Vec::new();
    for (_, bytes) in files {
        pad_to(&mut data, 32);
        offsets.push(data_start + data.len());
        data.extend_from_slice(bytes);
    }

    let mut out = vec![0u8; 0x20];
    out[..4].copy_from_slice(&[0x55, 0xAA, 0x38, 0x2D]);
    put_u32(&mut out, 0x04, root_off as u32);
    put_u32(&mut out, 0x08, header_size as u32);
    put_u32(&mut out, 0x0C, data_start as u32);
    for (node, name_off) in nodes.iter().zip(&name_offsets) {
        let kind = if node.folder { 1u32 << 24 } else { 0 };
        out.extend_from_slice(&(kind | name_off).to_be_bytes());
        if node.folder {
            out.extend_from_slice(&(node.value as u32).to_be_bytes());
            out.extend_from_slice(&(node.end as u32).to_be_bytes());
        } else {
            out.extend_from_slice(&(offsets[node.value] as u32).to_be_bytes());
            out.extend_from_slice(&(files[node.value].1.len() as u32).to_be_bytes());
        }
    }
    out.extend_from_slice(&strings);
    out.resize(data_start, 0);
    out.extend_from_slice(&data);
    out
}
