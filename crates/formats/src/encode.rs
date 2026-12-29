//! Writers for the formats this crate reads. They exist so the readers can be tested against
//! known data and so `examples/dev_fixture` can build a stand-in game folder out of test
//! patterns. The launcher itself never writes these formats.

use super::gxtex;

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
// Yaz0 and archives: shared with the other tools, in `sb4-assets`
// ---------------------------------------------------------------------------------------------

pub use sb4_assets::encode::{rarc_build, rarc_hash, u8_build, yaz0_encode};

// ---------------------------------------------------------------------------------------------
// Textures
// ---------------------------------------------------------------------------------------------

/// A picture to encode: `rgba` is `width * height * 4` bytes.
pub struct TextureSpec<'a> {
    pub name: &'a str,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub rgba: &'a [u8],
}

fn quantize(v: u8, bits: u32) -> u16 {
    let max = (1u32 << bits) - 1;
    ((v as u32 * max + 127) / 255) as u16
}

/// Encodes RGBA pixels into a GX texture format. Supports the non-indexed, non-compressed
/// formats. Intensity formats take their value from the red channel.
pub fn gx_encode(format: u32, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let (bw, bh, _) = gxtex::block_layout(format).expect("unsupported format");
    let (w, h) = (width as usize, height as usize);
    let px = |x: usize, y: usize| -> [u8; 4] {
        if x < w && y < h {
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4]
                .try_into()
                .unwrap()
        } else {
            [0, 0, 0, 0]
        }
    };
    let mut out = Vec::new();
    for by in (0..h).step_by(bh) {
        for bx in (0..w).step_by(bw) {
            match format {
                gxtex::I4 => {
                    for y in 0..8 {
                        for x in (0..8).step_by(2) {
                            let hi = quantize(px(bx + x, by + y)[0], 4) as u8;
                            let lo = quantize(px(bx + x + 1, by + y)[0], 4) as u8;
                            out.push((hi << 4) | lo);
                        }
                    }
                }
                gxtex::I8 => {
                    for y in 0..4 {
                        for x in 0..8 {
                            out.push(px(bx + x, by + y)[0]);
                        }
                    }
                }
                gxtex::IA4 => {
                    for y in 0..4 {
                        for x in 0..8 {
                            let p = px(bx + x, by + y);
                            out.push(((quantize(p[3], 4) as u8) << 4) | quantize(p[0], 4) as u8);
                        }
                    }
                }
                gxtex::IA8 => {
                    for y in 0..4 {
                        for x in 0..4 {
                            let p = px(bx + x, by + y);
                            out.push(p[3]);
                            out.push(p[0]);
                        }
                    }
                }
                gxtex::RGB565 => {
                    for y in 0..4 {
                        for x in 0..4 {
                            let p = px(bx + x, by + y);
                            let v = (quantize(p[0], 5) << 11)
                                | (quantize(p[1], 6) << 5)
                                | quantize(p[2], 5);
                            out.extend_from_slice(&v.to_be_bytes());
                        }
                    }
                }
                gxtex::RGB5A3 => {
                    for y in 0..4 {
                        for x in 0..4 {
                            let p = px(bx + x, by + y);
                            let v = if p[3] == 255 {
                                0x8000
                                    | (quantize(p[0], 5) << 10)
                                    | (quantize(p[1], 5) << 5)
                                    | quantize(p[2], 5)
                            } else {
                                (quantize(p[3], 3) << 12)
                                    | (quantize(p[0], 4) << 8)
                                    | (quantize(p[1], 4) << 4)
                                    | quantize(p[2], 4)
                            };
                            out.extend_from_slice(&v.to_be_bytes());
                        }
                    }
                }
                gxtex::RGBA8 => {
                    let mut ar = [0u8; 32];
                    let mut gb = [0u8; 32];
                    for y in 0..4 {
                        for x in 0..4 {
                            let p = px(bx + x, by + y);
                            let i = (y * 4 + x) * 2;
                            ar[i] = p[3];
                            ar[i + 1] = p[0];
                            gb[i] = p[1];
                            gb[i + 1] = p[2];
                        }
                    }
                    out.extend_from_slice(&ar);
                    out.extend_from_slice(&gb);
                }
                _ => panic!("gx_encode does not write format {format}"),
            }
        }
    }
    out
}

/// Builds a TPL file with one entry per picture.
pub fn tpl_build(images: &[TextureSpec]) -> Vec<u8> {
    let mut out = vec![0u8; 12 + images.len() * 8];
    put_u32(&mut out, 0, 0x0020_AF30);
    put_u32(&mut out, 4, images.len() as u32);
    put_u32(&mut out, 8, 12);
    for (i, image) in images.iter().enumerate() {
        pad_to(&mut out, 4);
        let header = out.len();
        put_u32(&mut out, 12 + i * 8, header as u32);
        out.resize(header + 0x24, 0);
        put_u16(&mut out, header, image.height as u16);
        put_u16(&mut out, header + 2, image.width as u16);
        put_u32(&mut out, header + 4, image.format);
        put_u32(&mut out, header + 0x14, 1);
        put_u32(&mut out, header + 0x18, 1);
        pad_to(&mut out, 32);
        let data = out.len();
        put_u32(&mut out, header + 8, data as u32);
        out.extend_from_slice(&gx_encode(
            image.format,
            image.width,
            image.height,
            image.rgba,
        ));
    }
    out
}

fn bti_header(image: &TextureSpec, data_offset: u32) -> [u8; 0x20] {
    let mut h = [0u8; 0x20];
    h[0] = image.format as u8;
    h[1] = 1;
    h[2..4].copy_from_slice(&(image.width as u16).to_be_bytes());
    h[4..6].copy_from_slice(&(image.height as u16).to_be_bytes());
    h[0x14] = 1;
    h[0x15] = 1;
    h[0x18] = 1;
    h[0x1C..0x20].copy_from_slice(&data_offset.to_be_bytes());
    h
}

/// Builds a standalone BTI texture.
pub fn bti_build(image: &TextureSpec) -> Vec<u8> {
    let mut out = bti_header(image, 0x20).to_vec();
    out.extend_from_slice(&gx_encode(
        image.format,
        image.width,
        image.height,
        image.rgba,
    ));
    out
}

/// Builds a minimal model file whose only real content is a `TEX1` texture section, preceded by
/// a dummy section so the reader has to walk the section list.
pub fn model_build(images: &[TextureSpec]) -> Vec<u8> {
    let mut out = vec![0u8; 0x20];
    out[..8].copy_from_slice(b"J3D2bdl4");
    put_u32(&mut out, 0x0C, 2);
    out.extend_from_slice(b"INF1");
    out.extend_from_slice(&0x20u32.to_be_bytes());
    out.resize(0x40, 0);

    let headers = 0x20usize;
    let mut body = vec![0u8; headers + images.len() * 0x20];
    body[..4].copy_from_slice(b"TEX1");
    put_u16(&mut body, 0x08, images.len() as u16);
    put_u16(&mut body, 0x0A, 0xFFFF);
    put_u32(&mut body, 0x0C, headers as u32);
    for (i, image) in images.iter().enumerate() {
        pad_to(&mut body, 32);
        let header_at = headers + i * 0x20;
        let data_offset = (body.len() - header_at) as u32;
        body[header_at..header_at + 0x20].copy_from_slice(&bti_header(image, data_offset));
        body.extend_from_slice(&gx_encode(
            image.format,
            image.width,
            image.height,
            image.rgba,
        ));
    }
    pad_to(&mut body, 4);
    // Name table: count, padding, (hash, offset) pairs, strings.
    let names = body.len();
    put_u32(&mut body, 0x10, names as u32);
    body.extend_from_slice(&(images.len() as u16).to_be_bytes());
    body.extend_from_slice(&0xFFFFu16.to_be_bytes());
    let mut string_off = 4 + images.len() * 4;
    for image in images {
        body.extend_from_slice(&rarc_hash(image.name).to_be_bytes());
        body.extend_from_slice(&(string_off as u16).to_be_bytes());
        string_off += image.name.len() + 1;
    }
    for image in images {
        body.extend_from_slice(image.name.as_bytes());
        body.push(0);
    }
    pad_to(&mut body, 32);
    let size = body.len() as u32;
    put_u32(&mut body, 0x04, size);
    out.extend_from_slice(&body);
    let total = out.len() as u32;
    put_u32(&mut out, 0x08, total);
    out
}

// ---------------------------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------------------------

pub struct GlyphSpec {
    pub code: u16,
    pub left: i8,
    pub width: u8,
    pub advance: i8,
    /// `cell_width * cell_height` coverage values.
    pub alpha: Vec<u8>,
}

pub struct FontSpec {
    pub cell_width: u32,
    pub cell_height: u32,
    pub baseline: i8,
    pub line_feed: i8,
    pub sheet_width: u32,
    pub sheet_height: u32,
    /// `gxtex::I4` or `gxtex::IA4`.
    pub sheet_format: u32,
    /// Code of the glyph drawn for missing characters.
    pub alter_code: u16,
    pub glyphs: Vec<GlyphSpec>,
}

/// Builds a BRFNT font. Runs of three or more consecutive codes get a direct character map;
/// everything else goes in one scan map.
pub fn brfnt_build(spec: &FontSpec) -> Vec<u8> {
    let mut glyphs: Vec<&GlyphSpec> = spec.glyphs.iter().collect();
    glyphs.sort_by_key(|g| g.code);

    let per_row = (spec.sheet_width - 1) / (spec.cell_width + 1);
    let per_column = (spec.sheet_height - 1) / (spec.cell_height + 1);
    let per_sheet = (per_row * per_column) as usize;
    assert!(per_sheet > 0, "sheet too small for one cell");
    let sheet_count = glyphs.len().div_ceil(per_sheet).max(1);

    let mut sheets = Vec::new();
    for s in 0..sheet_count {
        let mut rgba = vec![0u8; (spec.sheet_width * spec.sheet_height * 4) as usize];
        for (n, glyph) in glyphs
            .iter()
            .enumerate()
            .skip(s * per_sheet)
            .take(per_sheet)
        {
            let cell = (n % per_sheet) as u32;
            let x0 = (cell % per_row) * (spec.cell_width + 1) + 1;
            let y0 = (cell / per_row) * (spec.cell_height + 1) + 1;
            for y in 0..spec.cell_height {
                for x in 0..spec.cell_width {
                    let a = glyph.alpha[(y * spec.cell_width + x) as usize];
                    let at = (((y0 + y) * spec.sheet_width + x0 + x) * 4) as usize;
                    let px = if spec.sheet_format == gxtex::IA4 {
                        [255, 255, 255, a]
                    } else {
                        [a, a, a, a]
                    };
                    rgba[at..at + 4].copy_from_slice(&px);
                }
            }
        }
        sheets.push(gx_encode(
            spec.sheet_format,
            spec.sheet_width,
            spec.sheet_height,
            &rgba,
        ));
    }
    let sheet_size = sheets[0].len();

    let alter_index = glyphs
        .iter()
        .position(|g| g.code == spec.alter_code)
        .unwrap_or(0);

    let mut out = vec![0u8; 0x10];
    out[..4].copy_from_slice(b"RFNT");
    put_u16(&mut out, 4, 0xFEFF);
    put_u16(&mut out, 6, 0x0104);
    put_u16(&mut out, 12, 0x10);

    // FINF
    let finf = out.len() + 8;
    out.extend_from_slice(b"FINF");
    out.extend_from_slice(&0x20u32.to_be_bytes());
    out.resize(finf + 0x18, 0);
    out[finf] = 1;
    out[finf + 1] = spec.line_feed as u8;
    put_u16(&mut out, finf + 2, alter_index as u16);
    out[finf + 4] = 0;
    out[finf + 5] = spec.cell_width as u8;
    out[finf + 6] = spec.cell_width as u8;
    out[finf + 7] = 1;
    out[finf + 20] = spec.cell_height as u8;
    out[finf + 21] = spec.cell_width as u8;
    out[finf + 22] = spec.baseline as u8;
    let mut blocks = 1u16;

    // TGLP
    let tglp_block = out.len();
    let tglp = tglp_block + 8;
    out.extend_from_slice(b"TGLP");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.resize(tglp + 0x18, 0);
    out[tglp] = spec.cell_width as u8;
    out[tglp + 1] = spec.cell_height as u8;
    out[tglp + 2] = spec.baseline as u8;
    out[tglp + 3] = spec.cell_width as u8;
    put_u32(&mut out, tglp + 4, sheet_size as u32);
    put_u16(&mut out, tglp + 8, sheet_count as u16);
    put_u16(&mut out, tglp + 10, spec.sheet_format as u16);
    put_u16(&mut out, tglp + 12, per_row as u16);
    put_u16(&mut out, tglp + 14, per_column as u16);
    put_u16(&mut out, tglp + 16, spec.sheet_width as u16);
    put_u16(&mut out, tglp + 18, spec.sheet_height as u16);
    pad_to(&mut out, 32);
    let sheet_data = out.len();
    put_u32(&mut out, tglp + 20, sheet_data as u32);
    for sheet in &sheets {
        out.extend_from_slice(sheet);
    }
    pad_to(&mut out, 4);
    let tglp_size = (out.len() - tglp_block) as u32;
    put_u32(&mut out, tglp_block + 4, tglp_size);
    put_u32(&mut out, finf + 8, tglp as u32);
    blocks += 1;

    // CWDH: one range covering every glyph.
    let cwdh_block = out.len();
    let cwdh = cwdh_block + 8;
    out.extend_from_slice(b"CWDH");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&((glyphs.len().max(1) - 1) as u16).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    for glyph in &glyphs {
        out.push(glyph.left as u8);
        out.push(glyph.width);
        out.push(glyph.advance as u8);
    }
    pad_to(&mut out, 4);
    let cwdh_size = (out.len() - cwdh_block) as u32;
    put_u32(&mut out, cwdh_block + 4, cwdh_size);
    put_u32(&mut out, finf + 12, cwdh as u32);
    blocks += 1;

    // CMAP chain.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut scattered: Vec<usize> = Vec::new();
    let mut i = 0;
    while i < glyphs.len() {
        let mut j = i;
        while j + 1 < glyphs.len() && glyphs[j + 1].code == glyphs[j].code + 1 {
            j += 1;
        }
        if j - i + 1 >= 3 {
            runs.push((i, j));
        } else {
            scattered.extend(i..=j);
        }
        i = j + 1;
    }
    // Where the previous map's "next" pointer lives; the first one is in FINF.
    let mut link_at = finf + 16;
    for (first, last) in runs {
        let block = out.len();
        out.extend_from_slice(b"CMAP");
        out.extend_from_slice(&(8u32 + 12 + 4).to_be_bytes());
        out.extend_from_slice(&glyphs[first].code.to_be_bytes());
        out.extend_from_slice(&glyphs[last].code.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(first as u16).to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        put_u32(&mut out, link_at, (block + 8) as u32);
        link_at = block + 8 + 8;
        blocks += 1;
    }
    if !scattered.is_empty() {
        let block = out.len();
        out.extend_from_slice(b"CMAP");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0xFFFFu16.to_be_bytes());
        out.extend_from_slice(&2u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(scattered.len() as u16).to_be_bytes());
        for index in &scattered {
            out.extend_from_slice(&glyphs[*index].code.to_be_bytes());
            out.extend_from_slice(&(*index as u16).to_be_bytes());
        }
        pad_to(&mut out, 4);
        let size = (out.len() - block) as u32;
        put_u32(&mut out, block + 4, size);
        put_u32(&mut out, link_at, (block + 8) as u32);
        blocks += 1;
    }

    put_u16(&mut out, 14, blocks);
    let total = out.len() as u32;
    put_u32(&mut out, 8, total);
    out
}

// ---------------------------------------------------------------------------------------------
// Sounds
// ---------------------------------------------------------------------------------------------

pub struct WaveSpec {
    pub samples: Vec<i16>,
    pub sample_rate: f32,
    pub root_key: u8,
}

/// Builds a wave table and the `.aw` files it points at, storing every wave as 16-bit PCM.
/// The table's number is 1 and its waves are numbered 0, 1, 2... across the groups.
/// Returns the table and each file's name and bytes.
pub fn wsys_build(groups: &[(&str, Vec<WaveSpec>)]) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    wsys_build_numbered(1, groups)
}

/// [`wsys_build`] with a chosen table number.
pub fn wsys_build_numbered(
    table_id: u32,
    groups: &[(&str, Vec<WaveSpec>)],
) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    let mut out = vec![0u8; 0x20];
    out[..4].copy_from_slice(b"WSYS");
    put_u32(&mut out, 0x08, table_id);

    let winf = out.len();
    put_u32(&mut out, 0x10, winf as u32);
    out.extend_from_slice(b"WINF");
    out.extend_from_slice(&(groups.len() as u32).to_be_bytes());
    out.resize(out.len() + groups.len() * 4, 0);

    let mut files = Vec::new();
    for (g, (aw_name, waves)) in groups.iter().enumerate() {
        pad_to(&mut out, 4);
        let group = out.len();
        put_u32(&mut out, winf + 8 + g * 4, group as u32);
        let mut name = [0u8; 0x70];
        name[..aw_name.len()].copy_from_slice(aw_name.as_bytes());
        out.extend_from_slice(&name);
        out.extend_from_slice(&(waves.len() as u32).to_be_bytes());
        out.resize(out.len() + waves.len() * 4, 0);

        let mut aw = Vec::new();
        for (w, wave) in waves.iter().enumerate() {
            let entry = out.len();
            put_u32(&mut out, group + 0x74 + w * 4, entry as u32);
            // Waves are aligned to 32 bytes inside the .aw file.
            pad_to(&mut aw, 32);
            let offset = aw.len() as u32;
            for s in &wave.samples {
                aw.extend_from_slice(&s.to_be_bytes());
            }
            out.resize(entry + 0x2C, 0);
            out[entry] = 0xFF;
            out[entry + 1] = super::jaudio::FORMAT_PCM16;
            out[entry + 2] = wave.root_key;
            out[entry + 4..entry + 8].copy_from_slice(&wave.sample_rate.to_bits().to_be_bytes());
            put_u32(&mut out, entry + 0x08, offset);
            put_u32(&mut out, entry + 0x0C, (wave.samples.len() * 2) as u32);
            put_u32(&mut out, entry + 0x1C, wave.samples.len() as u32);
        }
        files.push((aw_name.to_string(), aw));
    }

    // The scene list: one scene per group, each listing (file index, wave number) per wave.
    pad_to(&mut out, 4);
    let wbct = out.len();
    put_u32(&mut out, 0x14, wbct as u32);
    out.extend_from_slice(b"WBCT");
    out.extend_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    out.extend_from_slice(&(groups.len() as u32).to_be_bytes());
    out.resize(out.len() + groups.len() * 4, 0);
    let mut next_id = 0u16;
    for (g, (_, waves)) in groups.iter().enumerate() {
        pad_to(&mut out, 4);
        let scene = out.len();
        put_u32(&mut out, wbct + 12 + g * 4, scene as u32);
        out.extend_from_slice(b"SCNE");
        out.extend_from_slice(&[0; 8]);
        let list = scene + 0x18;
        out.extend_from_slice(&(list as u32).to_be_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(b"C-DF");
        out.extend_from_slice(&(waves.len() as u32).to_be_bytes());
        let entries = out.len() + waves.len() * 4;
        for w in 0..waves.len() {
            out.extend_from_slice(&((entries + w * 8) as u32).to_be_bytes());
        }
        for _ in 0..waves.len() {
            out.extend_from_slice(&(g as u16).to_be_bytes());
            out.extend_from_slice(&next_id.to_be_bytes());
            out.extend_from_slice(&[0; 4]);
            next_id += 1;
        }
    }
    pad_to(&mut out, 32);
    let total = out.len() as u32;
    put_u32(&mut out, 0x04, total);
    (out, files)
}

/// One instrument: key regions as (highest key, wave number, volume, pitch), and how long its
/// notes take to fade, in envelope units (600 per second).
pub struct InstrumentSpec {
    pub regions: Vec<(u8, u16, f32, f32)>,
    pub release_units: u16,
}

/// One sound effect: its name and its sequence bytes. When the sequence opens a second track
/// (`C1 00 FF FF FF` at its start), `child_at` is where in the sequence that track begins, and
/// the placeholder address is filled in.
pub struct SoundSpec {
    pub name: &'static str,
    pub sequence: Vec<u8>,
    pub child_at: Option<usize>,
}

/// A whole sound bank with one wave table, one instrument bank and one group of sounds.
pub struct BankSpec {
    pub table_id: u32,
    pub aw_name: &'static str,
    pub waves: Vec<WaveSpec>,
    pub bank_id: u32,
    pub instruments: Vec<InstrumentSpec>,
    pub sounds: Vec<SoundSpec>,
}

/// Builds a sound bank file and the `.aw` file its waves live in.
pub fn baa_build(spec: &BankSpec) -> (Vec<u8>, Vec<(String, Vec<u8>)>) {
    // Names: one section ("SE") holding one group ("SYSTEM").
    let mut names = vec![0u8; 0x20];
    names[..4].copy_from_slice(b"BSTN");
    put_u32(&mut names, 0x08, 0x0100_0000);
    put_u32(&mut names, 0x0C, 0x20);
    let count = spec.sounds.len();
    let section = 0x28usize;
    let group = section + 12;
    let strings = group + 8 + count * 4;
    names.resize(strings, 0);
    put_u32(&mut names, 0x20, 1);
    put_u32(&mut names, 0x24, section as u32);
    put_u32(&mut names, section, 1);
    put_u32(&mut names, section + 8, group as u32);
    put_u32(&mut names, group, count as u32);
    let add_string = |names: &mut Vec<u8>, text: &str| -> u32 {
        let at = names.len() as u32;
        names.extend_from_slice(text.as_bytes());
        names.push(0);
        at
    };
    let at = add_string(&mut names, "SE");
    put_u32(&mut names, section + 4, at);
    let at = add_string(&mut names, "SYSTEM");
    put_u32(&mut names, group + 4, at);
    for (i, sound) in spec.sounds.iter().enumerate() {
        let at = add_string(&mut names, sound.name);
        put_u32(&mut names, group + 8 + i * 4, at);
    }
    pad_to(&mut names, 4);

    // Sequences: a group table of offsets, then the sequences themselves.
    let mut sequences = vec![0u8; 12];
    sequences[..2].copy_from_slice(b"SC");
    put_u16(&mut sequences, 2, 1);
    put_u32(&mut sequences, 8, 12);
    sequences.extend_from_slice(&(count as u32).to_be_bytes());
    let table = sequences.len();
    sequences.resize(table + count * 4, 0);
    // Room where the game keeps its shared routines, so sound addresses are not tiny.
    sequences.resize(sequences.len() + 0x80, 0xFF);
    for (i, sound) in spec.sounds.iter().enumerate() {
        let at = sequences.len();
        put_u32(&mut sequences, table + i * 4, at as u32);
        sequences.extend_from_slice(&sound.sequence);
        if let Some(child) = sound.child_at {
            let address = (at + child) as u32;
            sequences[at + 2..at + 5].copy_from_slice(&address.to_be_bytes()[1..]);
        }
    }
    pad_to(&mut sequences, 4);
    let size = sequences.len() as u32;
    put_u32(&mut sequences, 4, size);

    // Instruments: envelopes, oscillators, the instruments, and the program list.
    let mut envelopes = Vec::new();
    let mut oscillators = Vec::new();
    oscillators.extend_from_slice(&(spec.instruments.len() as u32).to_be_bytes());
    for instrument in &spec.instruments {
        let attack = envelopes.len() as u32;
        for value in [0i16, 0, 32767, 14, 0, 0] {
            envelopes.extend_from_slice(&value.to_be_bytes());
        }
        let release = envelopes.len() as u32;
        for value in [3i16, instrument.release_units as i16, 0, 15, 0, 0] {
            envelopes.extend_from_slice(&value.to_be_bytes());
        }
        oscillators.extend_from_slice(b"Osci");
        oscillators.extend_from_slice(&[0; 4]);
        oscillators.extend_from_slice(&1f32.to_bits().to_be_bytes());
        oscillators.extend_from_slice(&attack.to_be_bytes());
        oscillators.extend_from_slice(&release.to_be_bytes());
        oscillators.extend_from_slice(&1f32.to_bits().to_be_bytes());
        oscillators.extend_from_slice(&0f32.to_bits().to_be_bytes());
    }
    let mut bank = vec![0u8; 0x20];
    bank[..4].copy_from_slice(b"IBNK");
    put_u32(&mut bank, 0x08, spec.bank_id);
    put_u32(&mut bank, 0x0C, 1);
    let add_chunk = |bank: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| -> usize {
        pad_to(bank, 4);
        let at = bank.len();
        bank.extend_from_slice(tag);
        bank.extend_from_slice(&(body.len() as u32).to_be_bytes());
        bank.extend_from_slice(body);
        at
    };
    add_chunk(&mut bank, b"ENVT", &envelopes);
    add_chunk(&mut bank, b"OSCT", &oscillators);
    let mut body = Vec::new();
    let mut offsets = Vec::new();
    body.extend_from_slice(&(spec.instruments.len() as u32).to_be_bytes());
    for (i, instrument) in spec.instruments.iter().enumerate() {
        offsets.push(body.len());
        body.extend_from_slice(b"Inst");
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&(i as u32).to_be_bytes());
        body.extend_from_slice(&0u32.to_be_bytes());
        body.extend_from_slice(&(instrument.regions.len() as u32).to_be_bytes());
        for (top_key, wave, volume, pitch) in &instrument.regions {
            body.extend_from_slice(&[*top_key, 0, 0, 0]);
            body.extend_from_slice(&1u32.to_be_bytes());
            body.extend_from_slice(&[0x7F, 0, 0, 0]);
            body.extend_from_slice(&(spec.table_id as u16).to_be_bytes());
            body.extend_from_slice(&wave.to_be_bytes());
            body.extend_from_slice(&volume.to_bits().to_be_bytes());
            body.extend_from_slice(&pitch.to_bits().to_be_bytes());
        }
        body.extend_from_slice(&1f32.to_bits().to_be_bytes());
        body.extend_from_slice(&1f32.to_bits().to_be_bytes());
    }
    let instruments_at = add_chunk(&mut bank, b"INST", &body) + 8;
    let mut list = Vec::new();
    list.extend_from_slice(&(spec.instruments.len() as u32).to_be_bytes());
    for offset in offsets {
        list.extend_from_slice(&((instruments_at + offset) as u32).to_be_bytes());
    }
    add_chunk(&mut bank, b"LIST", &list);
    pad_to(&mut bank, 4);
    let size = bank.len() as u32;
    put_u32(&mut bank, 4, size);

    let (waves, files) = wsys_build_numbered(
        spec.table_id,
        &[(
            spec.aw_name,
            spec.waves
                .iter()
                .map(|w| WaveSpec {
                    samples: w.samples.clone(),
                    sample_rate: w.sample_rate,
                    root_key: w.root_key,
                })
                .collect(),
        )],
    );

    // The table of contents, then the parts.
    let header = 4 + 12 + 12 + 16 + 12 + 12 + 4;
    let table_at = header;
    let names_at = table_at + 0x20;
    let waves_at = names_at + names.len();
    let bank_at = waves_at + waves.len();
    let sequences_at = bank_at + bank.len();
    let mut out = b"AA_<".to_vec();
    for (tag, a, b) in [(b"bst ", table_at, names_at), (b"bstn", names_at, waves_at)] {
        out.extend_from_slice(tag);
        out.extend_from_slice(&(a as u32).to_be_bytes());
        out.extend_from_slice(&(b as u32).to_be_bytes());
    }
    out.extend_from_slice(b"ws  ");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&(waves_at as u32).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(b"bnk ");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&(bank_at as u32).to_be_bytes());
    out.extend_from_slice(b"bsc ");
    out.extend_from_slice(&(sequences_at as u32).to_be_bytes());
    out.extend_from_slice(&((sequences_at + sequences.len()) as u32).to_be_bytes());
    out.extend_from_slice(b">_AA");
    assert_eq!(out.len(), header);
    out.extend_from_slice(b"BST ");
    out.resize(names_at, 0);
    out.extend_from_slice(&names);
    out.extend_from_slice(&waves);
    out.extend_from_slice(&bank);
    out.extend_from_slice(&sequences);
    (out, files)
}

/// Builds an AST music stream of 16-bit PCM from one sample list per channel, in blocks of
/// `block_samples`. `looping` is the loop's start and end frame.
pub fn ast_build(
    channels: &[Vec<i16>],
    sample_rate: u32,
    looping: Option<(u32, u32)>,
    block_samples: usize,
) -> Vec<u8> {
    let frames = channels[0].len();
    let mut out = vec![0u8; 0x40];
    out[..4].copy_from_slice(b"STRM");
    put_u16(&mut out, 0x08, 1);
    put_u16(&mut out, 0x0A, 16);
    put_u16(&mut out, 0x0C, channels.len() as u16);
    put_u16(&mut out, 0x0E, if looping.is_some() { 0xFFFF } else { 0 });
    put_u32(&mut out, 0x10, sample_rate);
    put_u32(&mut out, 0x14, frames as u32);
    let (start, end) = looping.unwrap_or((0, 0));
    put_u32(&mut out, 0x18, start);
    put_u32(&mut out, 0x1C, end);
    put_u32(&mut out, 0x20, (block_samples * 2) as u32);
    let mut at = 0;
    while at < frames {
        let count = block_samples.min(frames - at);
        out.extend_from_slice(b"BLCK");
        out.extend_from_slice(&((count * 2) as u32).to_be_bytes());
        out.extend_from_slice(&[0; 0x18]);
        for channel in channels {
            for sample in &channel[at..at + count] {
                out.extend_from_slice(&sample.to_be_bytes());
            }
        }
        at += count;
    }
    let size = (out.len() - 0x40) as u32;
    put_u32(&mut out, 0x04, size);
    out
}
