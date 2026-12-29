//! BRLYT 2D layouts (`RLYT`): where the game puts each picture of a screen. The launcher reads
//! the title logo's layout so the logo is assembled the way the game assembles it.
//!
//! Only the resting position of each pane is read: position, size, opacity and the texture and
//! colours of its material. Animations are not played. Picture panes and window panes (the
//! boxes the game stretches from corner pictures) are kept.

use super::be;

/// A picture pane, with its place in the layout worked out through its parents.
#[derive(Clone, Debug, PartialEq)]
pub struct PicturePane {
    pub name: String,
    /// Centre in layout units: x to the right, y down, from the centre of the layout.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// 0.0 to 1.0, including the parents' opacity where the pane inherits it.
    pub alpha: f32,
    pub visible: bool,
    /// File names of the material's textures, in order.
    pub textures: Vec<String>,
    /// The material's "white" colour: what a white texel is drawn as.
    pub white: [u8; 4],
    /// The material's "black" colour: what a black texel is drawn as.
    pub black: [u8; 4],
}

/// A window pane: a box the game builds from a corner picture repeated round it (or one per
/// corner), with a content area filling the inside.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowPane {
    pub name: String,
    /// Centre and size in layout units, as for [`PicturePane`].
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub alpha: f32,
    pub visible: bool,
    /// How far the content area reaches past the pane's edges: left, right, top, bottom.
    pub inflation: [f32; 4],
    /// Colours of the content area's corners: top left, top right, bottom left, bottom right.
    pub corners: [[u8; 4]; 4],
    /// The content area's material.
    pub content: Material,
    /// Each frame piece's material and how its picture is flipped, top left first.
    pub frames: Vec<(Material, u8)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// Picture panes in drawing order (back to front).
    pub pictures: Vec<PicturePane>,
    /// Window panes in drawing order.
    pub windows: Vec<WindowPane>,
}

/// A material's textures and its "black" and "white" colours.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub textures: Vec<String>,
    pub white: [u8; 4],
    pub black: [u8; 4],
}

/// Most frame pieces a window can have (one per corner and edge).
const MAX_FRAMES: usize = 8;

const MAX_SECTIONS: usize = 4096;
const MAX_DEPTH: usize = 32;

fn colour(d: &[u8], at: usize) -> Option<[u8; 4]> {
    let mut out = [0u8; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        // Stored as signed 16-bit values; anything outside 0..=255 is clamped.
        *slot = (be::u16(d, at + i * 2)? as i16).clamp(0, 255) as u8;
    }
    Some(out)
}

/// Parses a layout. `None` if the data is not a BRLYT.
pub fn decode(d: &[u8]) -> Option<Layout> {
    if d.get(..4)? != b"RLYT" || be::u16(d, 4)? != 0xFEFF {
        return None;
    }
    let mut at = be::u16(d, 12)? as usize;
    let sections = (be::u16(d, 14)? as usize).min(MAX_SECTIONS);

    let mut layout = Layout {
        width: 608.0,
        height: 456.0,
        pictures: Vec::new(),
        windows: Vec::new(),
    };
    let mut texture_names: Vec<String> = Vec::new();
    let mut materials: Vec<Material> = Vec::new();

    // Each open group of children: the parent's centre, scale and opacity.
    #[derive(Clone, Copy)]
    struct Frame {
        x: f32,
        y: f32,
        scale_x: f32,
        scale_y: f32,
        alpha: f32,
        visible: bool,
    }
    let root = Frame {
        x: 0.0,
        y: 0.0,
        scale_x: 1.0,
        scale_y: 1.0,
        alpha: 1.0,
        visible: true,
    };
    let mut stack = vec![root];
    // The pane most recently read; a following "children start" marker makes it the parent.
    let mut last = root;

    for _ in 0..sections {
        let magic = d.get(at..at + 4)?;
        let size = be::u32(d, at + 4)? as usize;
        if size < 8 {
            return None;
        }
        let body = at + 8;
        match magic {
            b"lyt1" => {
                layout.width = be::f32(d, body + 4)?;
                layout.height = be::f32(d, body + 8)?;
            }
            b"txl1" => {
                let count = be::u16(d, body)? as usize;
                for i in 0..count {
                    let offset = be::u32(d, body + 4 + i * 8)? as usize;
                    texture_names.push(be::cstr(d, body + 4 + offset, 128)?);
                }
            }
            b"mat1" => {
                let count = be::u16(d, body)? as usize;
                for i in 0..count {
                    // Material offsets are from the start of the section.
                    let material = at + be::u32(d, body + 4 + i * 4)? as usize;
                    let flags = be::u32(d, material + 0x3C)?;
                    let mut textures = Vec::new();
                    for t in 0..(flags & 0xF) as usize {
                        let index = be::u16(d, material + 0x40 + t * 4)? as usize;
                        textures.push(texture_names.get(index)?.clone());
                    }
                    materials.push(Material {
                        textures,
                        black: colour(d, material + 0x14)?,
                        white: colour(d, material + 0x1C)?,
                    });
                }
            }
            b"pan1" | b"pic1" | b"txt1" | b"wnd1" | b"bnd1" => {
                let parent = *stack.last()?;
                let flags = be::u8(d, body)?;
                let alpha = be::u8(d, body + 2)? as f32 / 255.0;
                let name = be::cstr(d, body + 4, 16)?;
                let tx = be::f32(d, body + 28)?;
                let ty = be::f32(d, body + 32)?;
                let sx = be::f32(d, body + 52)?;
                let sy = be::f32(d, body + 56)?;
                let width = be::f32(d, body + 60)?;
                let height = be::f32(d, body + 64)?;
                let frame = Frame {
                    x: parent.x + tx * parent.scale_x,
                    // The file's y axis points up; ours points down.
                    y: parent.y - ty * parent.scale_y,
                    scale_x: parent.scale_x * sx,
                    scale_y: parent.scale_y * sy,
                    // Bit 1 of the flags makes a pane's opacity apply to its children too.
                    alpha: if flags & 0x02 != 0 {
                        alpha * parent.alpha
                    } else {
                        parent.alpha
                    },
                    visible: parent.visible && flags & 0x01 != 0,
                };
                last = frame;
                if magic == b"pic1" {
                    let material = materials.get(be::u16(d, body + 84)? as usize)?;
                    layout.pictures.push(PicturePane {
                        name: name.clone(),
                        x: frame.x,
                        y: frame.y,
                        width: width * frame.scale_x,
                        height: height * frame.scale_y,
                        alpha: alpha * parent.alpha,
                        visible: frame.visible,
                        textures: material.textures.clone(),
                        white: material.white,
                        black: material.black,
                    });
                }
                if magic == b"wnd1" {
                    // A window that does not read is left out; the rest of the layout stands.
                    let window = (|| {
                        let float = |o: usize| be::f32(d, body + o);
                        let inflation = [float(68)?, float(72)?, float(76)?, float(80)?];
                        let count = (be::u8(d, body + 84)? as usize).min(MAX_FRAMES);
                        let content = at + be::u32(d, body + 88)? as usize;
                        let table = at + be::u32(d, body + 92)? as usize;
                        let mut corners = [[0u8; 4]; 4];
                        for (i, corner) in corners.iter_mut().enumerate() {
                            corner.copy_from_slice(d.get(content + i * 4..content + i * 4 + 4)?);
                        }
                        let content = materials.get(be::u16(d, content + 16)? as usize)?.clone();
                        let mut frames = Vec::new();
                        for i in 0..count {
                            let frame = at + be::u32(d, table + i * 4)? as usize;
                            let material = materials.get(be::u16(d, frame)? as usize)?.clone();
                            frames.push((material, be::u8(d, frame + 2)?));
                        }
                        Some(WindowPane {
                            name: name.clone(),
                            x: frame.x,
                            y: frame.y,
                            width: width * frame.scale_x,
                            height: height * frame.scale_y,
                            alpha: alpha * parent.alpha,
                            visible: frame.visible,
                            inflation,
                            corners,
                            content,
                            frames,
                        })
                    })();
                    layout.windows.extend(window);
                }
            }
            b"pas1" => {
                if stack.len() >= MAX_DEPTH {
                    return None;
                }
                stack.push(last);
            }
            b"pae1" => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            _ => {}
        }
        at = at.checked_add(size)?;
    }
    Some(layout)
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests {
    #[cfg(test)]
    use super::*;

    /// A pane for [`build`]: kind, name, flags, alpha, translate, scale, size, material.
    pub struct PaneSpec {
        pub kind: &'static [u8; 4],
        pub name: &'static str,
        pub flags: u8,
        pub alpha: u8,
        pub translate: (f32, f32),
        pub scale: (f32, f32),
        pub size: (f32, f32),
        pub material: u16,
    }

    pub enum Item {
        Pane(PaneSpec),
        Open,
        Close,
    }

    /// Builds a layout file. Each material is (texture indices, black colour, white colour).
    pub fn build(
        textures: &[&str],
        materials: &[(&[u16], [i16; 4], [i16; 4])],
        items: &[Item],
    ) -> Vec<u8> {
        fn section(out: &mut Vec<u8>, magic: &[u8; 4], body: &[u8]) {
            out.extend_from_slice(magic);
            out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
            out.extend_from_slice(body);
        }
        let mut out = vec![0u8; 16];
        out[..4].copy_from_slice(b"RLYT");
        out[4..6].copy_from_slice(&0xFEFFu16.to_be_bytes());
        out[12..14].copy_from_slice(&16u16.to_be_bytes());
        let mut sections = 0u16;

        let mut body = vec![0u8; 4];
        body.extend_from_slice(&608f32.to_bits().to_be_bytes());
        body.extend_from_slice(&456f32.to_bits().to_be_bytes());
        section(&mut out, b"lyt1", &body);
        sections += 1;

        let mut body = Vec::new();
        body.extend_from_slice(&(textures.len() as u16).to_be_bytes());
        body.extend_from_slice(&[0; 2]);
        let mut offset = textures.len() * 8;
        for name in textures {
            body.extend_from_slice(&(offset as u32).to_be_bytes());
            body.extend_from_slice(&[0; 4]);
            offset += name.len() + 1;
        }
        for name in textures {
            body.extend_from_slice(name.as_bytes());
            body.push(0);
        }
        while body.len() % 4 != 0 {
            body.push(0);
        }
        section(&mut out, b"txl1", &body);
        sections += 1;

        let mut body = Vec::new();
        body.extend_from_slice(&(materials.len() as u16).to_be_bytes());
        body.extend_from_slice(&[0; 2]);
        let table = body.len();
        body.resize(table + materials.len() * 4, 0);
        for (i, (indices, black, white)) in materials.iter().enumerate() {
            let at = body.len();
            // Offsets count from the section start, 8 bytes before the body.
            body[table + i * 4..table + i * 4 + 4]
                .copy_from_slice(&((at + 8) as u32).to_be_bytes());
            body.resize(at + 0x40, 0);
            body[at..at + 3].copy_from_slice(b"Mat");
            for c in 0..4 {
                body[at + 0x14 + c * 2..at + 0x16 + c * 2].copy_from_slice(&black[c].to_be_bytes());
                body[at + 0x1C + c * 2..at + 0x1E + c * 2].copy_from_slice(&white[c].to_be_bytes());
            }
            body[at + 0x3C..at + 0x40].copy_from_slice(&(indices.len() as u32).to_be_bytes());
            for index in indices.iter() {
                body.extend_from_slice(&index.to_be_bytes());
                body.extend_from_slice(&[0; 2]);
            }
        }
        section(&mut out, b"mat1", &body);
        sections += 1;

        for item in items {
            match item {
                Item::Open => section(&mut out, b"pas1", &[]),
                Item::Close => section(&mut out, b"pae1", &[]),
                Item::Pane(pane) => {
                    let mut body = vec![0u8; 68];
                    body[0] = pane.flags;
                    body[1] = 4;
                    body[2] = pane.alpha;
                    body[4..4 + pane.name.len()].copy_from_slice(pane.name.as_bytes());
                    let mut put = |at: usize, v: f32| {
                        body[at..at + 4].copy_from_slice(&v.to_bits().to_be_bytes())
                    };
                    put(28, pane.translate.0);
                    put(32, pane.translate.1);
                    put(52, pane.scale.0);
                    put(56, pane.scale.1);
                    put(60, pane.size.0);
                    put(64, pane.size.1);
                    if pane.kind == b"pic1" {
                        body.extend_from_slice(&[255; 16]);
                        body.extend_from_slice(&pane.material.to_be_bytes());
                        body.extend_from_slice(&[0; 2]);
                    }
                    section(&mut out, pane.kind, &body);
                }
            }
            sections += 1;
        }
        out[14..16].copy_from_slice(&sections.to_be_bytes());
        let total = out.len() as u32;
        out[8..12].copy_from_slice(&total.to_be_bytes());
        out
    }

    pub fn pane(
        kind: &'static [u8; 4],
        name: &'static str,
        alpha: u8,
        translate: (f32, f32),
        scale: (f32, f32),
        size: (f32, f32),
        material: u16,
    ) -> Item {
        Item::Pane(PaneSpec {
            kind,
            name,
            flags: 1,
            alpha,
            translate,
            scale,
            size,
            material,
        })
    }

    #[test]
    fn panes_are_placed_through_their_parents() {
        let file = build(
            &["Glow.tpl", "Logo.tpl", "Mask.tpl"],
            &[
                (&[0], [0, 160, 255, 0], [128, 255, 255, 0]),
                (&[1], [30, 30, 30, 0], [255, 255, 255, 255]),
                (&[2, 0], [0, 0, 0, 255], [300, -5, 255, 255]),
            ],
            &[
                pane(
                    b"pan1",
                    "Root",
                    255,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (608.0, 456.0),
                    0,
                ),
                Item::Open,
                pane(
                    b"pan1",
                    "Group",
                    255,
                    (10.0, 8.0),
                    (1.0, 1.0),
                    (30.0, 40.0),
                    0,
                ),
                Item::Open,
                pane(
                    b"pic1",
                    "PicGlow",
                    128,
                    (1.0, 65.0),
                    (2.0, 2.0),
                    (576.0, 352.0),
                    0,
                ),
                pane(
                    b"pic1",
                    "PicLogo",
                    255,
                    (0.0, 64.0),
                    (1.0, 1.0),
                    (440.0, 216.0),
                    1,
                ),
                Item::Open,
                pane(
                    b"pan1",
                    "Effect",
                    255,
                    (-50.0, 61.0),
                    (1.0, 1.0),
                    (10.0, 10.0),
                    0,
                ),
                Item::Close,
                pane(
                    b"pic1",
                    "PicMask",
                    255,
                    (5.0, -5.0),
                    (1.0, 1.0),
                    (512.0, 256.0),
                    2,
                ),
                Item::Close,
                pane(
                    b"pic1",
                    "PicFlash",
                    0,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (608.0, 456.0),
                    1,
                ),
                Item::Close,
            ],
        );
        let layout = decode(&file).unwrap();
        assert_eq!((layout.width, layout.height), (608.0, 456.0));
        let names: Vec<&str> = layout.pictures.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["PicGlow", "PicLogo", "PicMask", "PicFlash"]);

        // Positions add up through the parents; y is flipped to point down; scale grows size.
        let glow = &layout.pictures[0];
        assert_eq!((glow.x, glow.y), (11.0, -73.0));
        assert_eq!((glow.width, glow.height), (1152.0, 704.0));
        assert!((glow.alpha - 128.0 / 255.0).abs() < 1e-6);
        assert_eq!(glow.textures, vec!["Glow.tpl"]);
        assert_eq!(glow.white, [128, 255, 255, 0]);
        assert_eq!(glow.black, [0, 160, 255, 0]);

        let logo = &layout.pictures[1];
        assert_eq!(
            (logo.x, logo.y, logo.width, logo.height),
            (10.0, -72.0, 440.0, 216.0)
        );
        // The logo's child group does not shift the pane that follows it.
        let mask = &layout.pictures[2];
        assert_eq!((mask.x, mask.y), (15.0, -3.0));
        assert_eq!(mask.textures, vec!["Mask.tpl", "Glow.tpl"]);
        assert_eq!(
            mask.white,
            [255, 0, 255, 255],
            "colours are clamped to a byte"
        );
        // Back at the root after both groups close.
        let flash = &layout.pictures[3];
        assert_eq!((flash.x, flash.y, flash.alpha), (0.0, 0.0, 0.0));
    }

    #[test]
    fn hidden_parents_hide_their_children() {
        let mut hidden = PaneSpec {
            kind: b"pan1",
            name: "Hidden",
            flags: 0,
            alpha: 255,
            translate: (0.0, 0.0),
            scale: (1.0, 1.0),
            size: (10.0, 10.0),
            material: 0,
        };
        hidden.flags = 0;
        let file = build(
            &["A.tpl"],
            &[(&[0], [0; 4], [255; 4])],
            &[
                Item::Pane(hidden),
                Item::Open,
                pane(
                    b"pic1",
                    "Inside",
                    255,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (8.0, 8.0),
                    0,
                ),
                Item::Close,
                pane(
                    b"pic1",
                    "Outside",
                    255,
                    (0.0, 0.0),
                    (1.0, 1.0),
                    (8.0, 8.0),
                    0,
                ),
            ],
        );
        let layout = decode(&file).unwrap();
        assert!(!layout.pictures[0].visible);
        assert!(layout.pictures[1].visible);
    }

    #[test]
    fn damaged_layouts_never_panic() {
        assert!(decode(b"RLYT").is_none());
        assert!(decode(&[0; 64]).is_none());
        let file = build(
            &["A.tpl"],
            &[(&[0], [0; 4], [255; 4])],
            &[pane(
                b"pic1",
                "P",
                255,
                (1.0, 2.0),
                (1.0, 1.0),
                (8.0, 8.0),
                0,
            )],
        );
        for cut in 0..file.len() {
            let _ = decode(&file[..cut]);
        }
        for i in 0..file.len() {
            let mut bad = file.clone();
            bad[i] ^= 0xFF;
            let _ = decode(&bad);
        }
    }
}
