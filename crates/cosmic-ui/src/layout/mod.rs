//! The game's own 2D layouts (BRLYT panes and materials, BRLAN animations, BRFNT fonts, TPL
//! pictures), read from the player's copy and drawn as egui triangles, so our menus are made of
//! the game's buttons, windows, letters and animations.

mod animation;
mod draw;
mod files;
mod material;

pub use animation::Animation;
pub use draw::{HEIGHT, Painting};
pub use files::{Font, Instance, Pictures, Shared};
pub use material::Material;

use sb4_assets::be;

/// Red, green, blue and alpha. 1 is full; a material's own colours may go beyond.
pub type Colour = [f32; 4];
pub const WHITE: Colour = [1.0; 4];

/// The corners of a quad are always top left, top right, bottom left, bottom right.
pub type Corners<T> = [T; 4];

const WHOLE_PICTURE: Corners<[f32; 2]> = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];

#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    pub material: usize,
    pub colours: Corners<Colour>,
    pub uv: Corners<[f32; 2]>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub text: String,
    pub material: usize,
    pub font: usize,
    /// Where the text stands in its pane: 0 to 8, left to right, then top to bottom.
    pub position: u8,
    /// How lines stand to each other: 0 as `position`, else left, middle, right.
    pub align: u8,
    pub top: Colour,
    pub bottom: Colour,
    pub size: [f32; 2],
    pub letter_space: f32,
    pub line_space: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub content: Quad,
    /// How far the content reaches past the pane: left, right, top, bottom.
    pub inflate: [f32; 4],
    /// The materials of its corners: one mirrored, or top left, top right, bottom left, bottom right.
    pub frames: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Empty,
    Picture(Quad),
    Text(Text),
    Window(Window),
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub name: String,
    pub kind: Kind,
    pub visible: bool,
    /// Its transparency is its children's too.
    pub fades_children: bool,
    /// Which of its points its place is: 0 to 8, left to right, then bottom to top.
    pub origin: u8,
    pub alpha: f32,
    pub at: [f32; 2],
    /// Degrees, anticlockwise.
    pub turn: f32,
    pub scale: [f32; 2],
    pub size: [f32; 2],
    parent: Option<usize>,
    children: Vec<usize>,
}

impl Pane {
    /// Its left and top edges, from its own place.
    fn corner(&self) -> [f32; 2] {
        let [w, h] = self.size;
        let x = match self.origin % 3 {
            0 => 0.0,
            1 => -w / 2.0,
            _ => -w,
        };
        let y = match self.origin / 3 {
            0 => 0.0,
            1 => h / 2.0,
            _ => h,
        };
        [x, y]
    }

    pub fn text_mut(&mut self) -> Option<&mut Text> {
        match &mut self.kind {
            Kind::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// A layout as read. Its places count from the middle of the screen, upwards.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub pictures: Vec<String>,
    pub fonts: Vec<String>,
    pub materials: Vec<Material>,
    panes: Vec<Pane>,
}

impl Layout {
    pub fn read(data: &[u8]) -> Option<Layout> {
        if !data.starts_with(b"RLYT") {
            return None;
        }
        let mut layout = Layout::default();
        let mut parents: Vec<usize> = Vec::new();
        for (kind, section) in sections(data)? {
            match kind {
                b"txl1" => layout.pictures = names(section, be::u16(section, 8)?, 12, 8)?,
                b"fnl1" => layout.fonts = names(section, be::u16(section, 8)?, 12, 8)?,
                b"mat1" => layout.materials = Material::read_all(section)?,
                b"pan1" | b"bnd1" | b"pic1" | b"txt1" | b"wnd1" => {
                    let mut pane = read_pane(kind, section)?;
                    pane.parent = parents.last().copied();
                    let index = layout.panes.len();
                    if let Some(parent) = pane.parent {
                        layout.panes[parent].children.push(index);
                    }
                    layout.panes.push(pane);
                }
                b"pas1" => parents.push(layout.panes.len().checked_sub(1)?),
                b"pae1" => {
                    parents.pop();
                }
                _ => {}
            }
        }
        (!layout.panes.is_empty()).then_some(layout)
    }

    pub fn find(&self, name: &str) -> Option<&Pane> {
        self.panes.iter().find(|pane| pane.name == name)
    }

    pub fn find_mut(&mut self, name: &str) -> Option<&mut Pane> {
        self.panes.iter_mut().find(|pane| pane.name == name)
    }

    pub fn material_mut(&mut self, name: &str) -> Option<&mut Material> {
        self.materials.iter_mut().find(|material| material.name == name)
    }

    /// Adds a copy of a pane without its children, drawn right after it. It shares the material,
    /// so a material's animation reaches both; a pane's animation goes by name and does not.
    pub fn copy_pane(&mut self, from: &str, name: &str) -> Option<&mut Pane> {
        let source = self.panes.iter().position(|pane| pane.name == from)?;
        let parent = self.panes[source].parent?;
        let index = self.panes.len();
        self.panes.push(Pane { name: name.to_string(), children: Vec::new(), ..self.panes[source].clone() });
        let siblings = &mut self.panes[parent].children;
        let place = siblings.iter().position(|&pane| pane == source)? + 1;
        siblings.insert(place, index);
        self.panes.last_mut()
    }
}

/// The sections of a layout, animation or font file: what each is, and its bytes.
fn sections(data: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let mut at = usize::from(be::u16(data, 12)?);
    let mut found = Vec::new();
    for _ in 0..be::u16(data, 14)? {
        let size = (be::u32(data, at + 4)? as usize).max(8);
        let section = data.get(at..at.checked_add(size)?)?;
        found.push((&section[..4], section));
        at += size;
    }
    Some(found)
}

/// File names, found through a table of places that count from the table itself.
fn names(section: &[u8], count: u16, table: usize, stride: usize) -> Option<Vec<String>> {
    (0..usize::from(count)).map(|i| be::cstr(section, table + be::u32(section, table + i * stride)? as usize, 256)).collect()
}

/// A colour of four bytes.
fn colour(data: &[u8], at: usize) -> Option<Colour> {
    let bytes = data.get(at..at + 4)?;
    Some(std::array::from_fn(|i| f32::from(bytes[i]) / 255.0))
}

fn floats<const N: usize>(data: &[u8], at: usize) -> Option<[f32; N]> {
    let mut out = [0.0; N];
    for (i, value) in out.iter_mut().enumerate() {
        *value = be::f32(data, at + i * 4)?;
    }
    Some(out)
}

/// Four corner colours, a material's number, how many sets of picture corners, and the sets.
fn read_quad(data: &[u8], at: usize) -> Option<Quad> {
    let mut colours = [WHITE; 4];
    for (i, value) in colours.iter_mut().enumerate() {
        *value = colour(data, at + i * 4)?;
    }
    let uv = if be::u8(data, at + 18)? == 0 {
        WHOLE_PICTURE
    } else {
        let v: [f32; 8] = floats(data, at + 20)?;
        std::array::from_fn(|i| [v[i * 2], v[i * 2 + 1]])
    };
    Some(Quad { material: be::u16(data, at + 16)?.into(), colours, uv })
}

fn read_text(d: &[u8]) -> Option<Text> {
    let start = be::u32(d, 0x58)? as usize;
    let letters = (0..usize::from(be::u16(d, 0x4E)? / 2)).map_while(|i| be::u16(d, start + i * 2)).take_while(|&letter| letter != 0);
    Some(Text {
        text: char::decode_utf16(letters).map(|letter| letter.unwrap_or(' ')).collect(),
        material: be::u16(d, 0x50)?.into(),
        font: be::u16(d, 0x52)?.into(),
        position: be::u8(d, 0x54)?,
        align: be::u8(d, 0x55)?,
        top: colour(d, 0x5C)?,
        bottom: colour(d, 0x60)?,
        size: floats(d, 0x64)?,
        letter_space: be::f32(d, 0x6C)?,
        line_space: be::f32(d, 0x70)?,
    })
}

fn read_window(d: &[u8]) -> Option<Window> {
    let frames = be::u32(d, 0x64)? as usize;
    Some(Window {
        content: read_quad(d, be::u32(d, 0x60)? as usize)?,
        inflate: floats(d, 0x4C)?,
        frames: (0..usize::from(be::u8(d, 0x5C)?))
            .map(|i| Some(be::u16(d, be::u32(d, frames + i * 4)? as usize)?.into()))
            .collect::<Option<_>>()?,
    })
}

fn read_pane(kind: &[u8], d: &[u8]) -> Option<Pane> {
    let flags = be::u8(d, 8)?;
    Some(Pane {
        name: be::cstr(d, 0x0C, 16)?,
        kind: match kind {
            b"pic1" => Kind::Picture(read_quad(d, 0x4C)?),
            b"txt1" => Kind::Text(read_text(d)?),
            b"wnd1" => Kind::Window(read_window(d)?),
            _ => Kind::Empty,
        },
        visible: flags & 1 != 0,
        fades_children: flags & 2 != 0,
        origin: be::u8(d, 9)?,
        alpha: f32::from(be::u8(d, 10)?) / 255.0,
        at: floats(d, 0x24)?,
        turn: be::f32(d, 0x38)?,
        scale: floats(d, 0x3C)?,
        size: floats(d, 0x44)?,
        parent: None,
        children: Vec::new(),
    })
}
