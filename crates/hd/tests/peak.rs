//! What reading a picture of a texture pack holds at its most, against what a loading thread
//! sets aside for it (`bytes_to_read`): measured by counting every allocation.

use sb4_hd::community::{Limits, bytes_to_read, read};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(bytes: usize) {
    let now = NOW.fetch_add(bytes, Relaxed) + bytes;
    PEAK.fetch_max(now, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        NOW.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            if size >= layout.size() {
                grew(size - layout.size());
            } else {
                NOW.fetch_sub(layout.size() - size, Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// A PNG of `width` by `height` texels of `samples` bytes each (1 grey, 2 grey and alpha, 3 RGB,
/// 4 RGBA), its rows in order or interlaced (Adam7), compressed as an encoder would.
fn png(width: u32, height: u32, samples: usize, interlaced: bool, flat: bool) -> Vec<u8> {
    let texel = |x: u32, y: u32| -> Vec<u8> {
        let v = [(x * 7 + y) as u8, (y * 3) as u8 ^ (x as u8), ((x ^ y) * 13) as u8, 200u8.wrapping_add((x / 16) as u8)];
        if flat { vec![90; samples] } else { v[..samples].to_vec() }
    };
    // The passes of Adam7: first column and row, and the steps between.
    let passes: &[(u32, u32, u32, u32)] =
        if interlaced { &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] } else { &[(0, 0, 1, 1)] };
    let mut raw = Vec::new();
    for &(x0, y0, dx, dy) in passes {
        if x0 >= width || y0 >= height {
            continue;
        }
        for y in (y0..height).step_by(dy as usize) {
            raw.push(0);
            for x in (x0..width).step_by(dx as usize) {
                raw.extend(texel(x, y));
            }
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&raw).unwrap();
    let idat = z.finish().unwrap();
    let colour = [0u8, 0, 4, 2, 6][samples];
    let mut ihdr = Vec::new();
    ihdr.extend(width.to_be_bytes());
    ihdr.extend(height.to_be_bytes());
    ihdr.extend([8, colour, 0, 0, interlaced as u8]);
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", &ihdr), (b"IDAT", &idat), (b"IEND", &Vec::new())] {
        file.extend((data.len() as u32).to_be_bytes());
        let mut crc = crc32fast::Hasher::new();
        crc.update(kind);
        crc.update(data);
        file.extend(kind);
        file.extend(data);
        file.extend(crc.finalize().to_be_bytes());
    }
    file
}

#[test]
fn reading_a_png_holds_no_more_than_is_set_aside_for_it() {
    let dir = std::env::temp_dir().join(format!("sb4-hd-peak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut report = Vec::new();
    let kinds = (1..=4).flat_map(|s| [(s, false, false), (s, true, false), (s, false, true), (s, true, true)]);
    for ((samples, interlaced, flat), (width, height)) in kinds.flat_map(|k| [(1024, 512), (64, 64), (8, 4)].map(move |size| (k, size))) {
        {
            let name = format!("tex1_{width}x{height}_{samples}{}{}.png", if interlaced { "_i" } else { "" }, if flat { "_f" } else { "" });
            let path = dir.join(name);
            std::fs::write(&path, png(width, height, samples, interlaced, flat)).unwrap();
            let set_aside = bytes_to_read(&path, &Limits::ANY);
            let before = NOW.load(Relaxed);
            PEAK.store(before, Relaxed);
            let picture = read(&path, &Limits::ANY).unwrap();
            let held = PEAK.load(Relaxed) - before;
            assert_eq!(picture.levels.len(), 32 - width.max(height).leading_zeros() as usize);
            drop(picture);
            assert!(held <= set_aside, "{width}x{height}, {samples} samples, interlaced {interlaced}, one colour {flat}: held {held}, set aside {set_aside}");
            report.push(format!(
                "{width}x{height}, {samples} samples{}{}: held {held}, set aside {set_aside} ({:.3})",
                if interlaced { ", interlaced" } else { "" },
                if flat { ", one colour" } else { "" },
                held as f64 / set_aside as f64
            ));
        }
    }
    // `cargo test -p sb4-hd --test peak -- --nocapture` shows how close each comes.
    eprintln!("{}", report.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}
