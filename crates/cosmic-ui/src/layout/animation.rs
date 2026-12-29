//! Layout animations (BRLAN): curves over time for panes' places, sizes and colours and for
//! materials' colours and pictures.

use sb4_assets::be;

use super::{Colour, Kind, Layout, Material, Pane, floats, names, sections};

/// A value's course: steps from key to key, or a smooth curve through them.
#[derive(Clone, Debug)]
struct Curve {
    /// Which of a material's pictures it moves.
    picture: usize,
    target: usize,
    steps: bool,
    /// Frame, value, slope.
    keys: Vec<[f32; 3]>,
}

impl Curve {
    fn at(&self, frame: f32) -> f32 {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else { return 0.0 };
        if frame <= first[0] {
            return first[1];
        }
        if frame >= last[0] {
            return last[1];
        }
        let next = self.keys.partition_point(|key| key[0] <= frame);
        let ([from, a, slope_a], [to, b, slope_b]) = (self.keys[next - 1], self.keys[next]);
        if self.steps {
            return a;
        }
        let span = to - from;
        let t = (frame - from) / span;
        let (t2, t3) = (t * t, t * t * t);
        a * (2.0 * t3 - 3.0 * t2 + 1.0) + b * (3.0 * t2 - 2.0 * t3) + span * (slope_a * (t3 - 2.0 * t2 + t) + slope_b * (t3 - t2))
    }
}

#[derive(Clone, Debug)]
struct Track {
    /// A pane's or a material's name.
    name: String,
    of_material: bool,
    /// What is moved ("RLPA" and so on), and how.
    curves: Vec<([u8; 4], Curve)>,
}

#[derive(Clone, Debug, Default)]
pub struct Animation {
    pub frames: u16,
    pub loops: bool,
    pictures: Vec<String>,
    tracks: Vec<Track>,
}

impl Animation {
    pub fn read(data: &[u8]) -> Option<Animation> {
        if !data.starts_with(b"RLAN") {
            return None;
        }
        let section = sections(data)?.into_iter().find(|(kind, _)| kind == b"pai1")?.1;
        let table = be::u32(section, 16)? as usize;
        Some(Animation {
            frames: be::u16(section, 8)?,
            loops: be::u8(section, 10)? != 0,
            pictures: names(section, be::u16(section, 12)?, 20, 4)?,
            tracks: (0..usize::from(be::u16(section, 14)?))
                .map(|i| read_track(section.get(be::u32(section, table + i * 4)? as usize..)?))
                .collect::<Option<_>>()?,
        })
    }

    /// Puts the layout where it is at `frame`.
    pub fn apply(&self, layout: &mut Layout, frame: f32) {
        for track in &self.tracks {
            if !track.of_material {
                if let Some(pane) = layout.find_mut(&track.name) {
                    track.curves.iter().for_each(|(kind, curve)| move_pane(pane, kind, curve.target, curve.at(frame)));
                }
                continue;
            }
            for (kind, curve) in &track.curves {
                let value = curve.at(frame);
                if kind == b"RLTP" {
                    self.change_picture(layout, &track.name, curve.picture, value as usize);
                } else if let Some(material) = layout.material_mut(&track.name) {
                    move_material(material, kind, curve, value);
                }
            }
        }
    }

    fn change_picture(&self, layout: &mut Layout, material: &str, map: usize, picture: usize) {
        let Some(name) = self.pictures.get(picture) else { return };
        let index = layout.pictures.iter().position(|known| known == name).unwrap_or_else(|| {
            layout.pictures.push(name.clone());
            layout.pictures.len() - 1
        });
        if let Some(map) = layout.material_mut(material).and_then(|material| material.maps.get_mut(map)) {
            map.picture = index;
        }
    }
}

fn read_track(d: &[u8]) -> Option<Track> {
    let mut curves = Vec::new();
    for i in 0..usize::from(be::u8(d, 20)?) {
        let info = d.get(be::u32(d, 24 + i * 4)? as usize..)?;
        let kind = info.get(..4)?.try_into().ok()?;
        for target in 0..usize::from(be::u8(info, 4)?) {
            curves.push((kind, read_curve(info.get(be::u32(info, 8 + target * 4)? as usize..)?)?));
        }
    }
    Some(Track { name: be::cstr(d, 0, 20)?, of_material: be::u8(d, 21)? != 0, curves })
}

fn read_curve(d: &[u8]) -> Option<Curve> {
    let steps = be::u8(d, 2)? == 1;
    let first = be::u32(d, 8)? as usize;
    let keys = (0..usize::from(be::u16(d, 4)?)).map(|i| {
        if steps {
            let at = first + i * 8;
            Some([be::f32(d, at)?, be::u16(d, at + 4)?.into(), 0.0])
        } else {
            floats(d, first + i * 12)
        }
    });
    Some(Curve { picture: be::u8(d, 0)?.into(), target: be::u8(d, 1)?.into(), steps, keys: keys.collect::<Option<_>>()? })
}

fn move_pane(pane: &mut Pane, kind: &[u8; 4], target: usize, value: f32) {
    match (kind, target) {
        (b"RLPA", 0 | 1) => pane.at[target] = value,
        (b"RLPA", 5) => pane.turn = value,
        (b"RLPA", 6 | 7) => pane.scale[target - 6] = value,
        (b"RLPA", 8 | 9) => pane.size[target - 8] = value,
        (b"RLVI", _) => pane.visible = value != 0.0,
        (b"RLVC", 16) => pane.alpha = (value / 255.0).clamp(0.0, 1.0),
        (b"RLVC", 0..16) => {
            let corner = target / 4;
            let colour: &mut Colour = match &mut pane.kind {
                Kind::Picture(quad) => &mut quad.colours[corner],
                Kind::Window(window) => &mut window.content.colours[corner],
                Kind::Text(text) if corner < 2 => &mut text.top,
                Kind::Text(text) => &mut text.bottom,
                Kind::Empty => return,
            };
            colour[target % 4] = (value / 255.0).clamp(0.0, 1.0);
        }
        _ => {}
    }
}

fn move_material(material: &mut Material, kind: &[u8; 4], curve: &Curve, value: f32) {
    let target = curve.target;
    match (kind, target) {
        (b"RLMC", 0..32) => {
            let colour = match target / 4 {
                0 => &mut material.colour,
                n @ 1..=3 => &mut material.registers[n - 1],
                n => &mut material.constants[n - 4],
            };
            colour[target % 4] = value / 255.0;
        }
        (b"RLTS", 0..5) => {
            if let Some(moved) = material.moves.get_mut(curve.picture) {
                moved[target] = value;
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_meet_their_keys_and_hold_past_the_ends() {
        let mut curve = Curve { picture: 0, target: 0, steps: false, keys: vec![[10.0, 1.0, 0.0], [20.0, 3.0, 0.0]] };
        assert_eq!([0.0, 10.0, 20.0, 30.0].map(|frame| curve.at(frame)), [1.0, 1.0, 3.0, 3.0]);
        assert!((curve.at(15.0) - 2.0).abs() < 1e-6);
        curve.steps = true;
        assert_eq!(curve.at(19.9), 1.0);
    }
}
