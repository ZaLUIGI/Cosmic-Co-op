//! The World Map: the other players' heads over the galaxies they are in, and where each galaxy of a map is, which the game
//! needs to put a head there.
//!
//! The game says which map it is on with [`want_points`], and takes the places with [`points`] once the overlay has read them
//! from the game's files; it says where the heads go with [`set_heads`].

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use egui::{Color32, Pos2, Rect, Stroke, Vec2, pos2};
use sb4_formats::archive::Archive;
use sb4_formats::bcsv::{Table, Value};
use sb4_settings::Portrait;

use crate::faces::Faces;

use super::{Ink, UNIT_UV, see_through};

/// A galaxy's place on its map: where the map's point is, and above it.
pub type Places = HashMap<String, [f32; 3]>;

/// A head to draw: its point on the picture (-1 to 1 across and down) and its player's character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapHead {
    pub at: [f32; 2],
    pub face: Portrait,
}

#[derive(Default)]
struct Map {
    heads: Vec<MapHead>,
    /// The map the game is on, and the one whose galaxies were read last.
    wanted: String,
    read: Option<(String, Arc<Places>)>,
}

static MAP: Mutex<Map> = Mutex::new(Map { heads: Vec::new(), wanted: String::new(), read: None });

fn map() -> std::sync::MutexGuard<'static, Map> {
    MAP.lock().unwrap_or_else(|e| e.into_inner())
}

/// Shows these heads, and no others, until the next call.
pub fn set_heads(heads: Vec<MapHead>) {
    map().heads = heads;
}

/// The game is on this map ("WorldMap02Galaxy"): its galaxies' places are wanted.
pub fn want_points(world: &str) {
    let mut map = map();
    if map.wanted != world {
        map.wanted = world.to_owned();
    }
}

/// The places of the galaxies of `world`, once they are read. A map the files do not have gives none.
pub fn points(world: &str) -> Option<Arc<Places>> {
    map().read.as_ref().filter(|(read, _)| read == world).map(|(_, places)| places.clone())
}

pub(super) fn heads() -> Vec<MapHead> {
    map().heads.clone()
}

/// There are heads to show, or a map whose places are waited for.
pub(super) fn busy() -> bool {
    let map = map();
    !map.heads.is_empty() || (!map.wanted.is_empty() && map.read.as_ref().is_none_or(|(read, _)| *read != map.wanted))
}

/// Reads the places of the wanted map, if that has not been done. `files` is the game's `files` folder.
pub(super) fn load(files: &Path) {
    let world = {
        let map = map();
        if map.wanted.is_empty() || map.read.as_ref().is_some_and(|(read, _)| *read == map.wanted) {
            return;
        }
        map.wanted.clone()
    };
    let places = read_places(files, &world).unwrap_or_else(|| {
        eprintln!("[coop] the places of the galaxies on {world} cannot be read: no heads there");
        Places::new()
    });
    map().read = Some((world, Arc::new(places)));
}

/// How far above its point a galaxy's head floats, in the map's units.
const ABOVE: f32 = 900.0;
/// Where the map's own archive is: the first ten letters of the stage's name ("WorldMap02").
const NAME_LENGTH: usize = 10;
const MOST_GALAXIES: usize = 256;
const MOST_POINTS: usize = 1024;

fn read_places(files: &Path, world: &str) -> Option<Places> {
    let name = world.get(..NAME_LENGTH)?;
    let archive = Archive::open(std::fs::read(files.join("ObjectData").join(format!("{name}.arc"))).ok()?)?;
    let table = |file: &str| {
        let file = archive.files.iter().find(|f| f.name() == file)?;
        Table::decode(archive.bytes(file))
    };
    Some(galaxy_places(&table("Galaxy.bcsv")?, &table("PointPos.bcsv")?))
}

/// Each galaxy's place: its map point, moved by the galaxy's own offset and raised.
fn galaxy_places(galaxies: &Table, points: &Table) -> Places {
    let mut places = Places::new();
    for galaxy in 0..galaxies.len().min(MOST_GALAXIES) {
        let (Some(name), Some(index)) = (galaxies.text(galaxy, "StageName"), galaxies.int(galaxy, "PointPosIndex")) else { continue };
        let Some(point) = (0..points.len().min(MOST_POINTS)).find(|&p| points.int(p, "Index") == Some(index)) else { continue };
        let place = ["X", "Y", "Z"]
            .map(|axis| Some(float(points, point, &format!("PointPos{axis}"))? + float(galaxies, galaxy, &format!("PosOffset{axis}"))?));
        if let [Some(x), Some(y), Some(z)] = place {
            places.insert(name.to_owned(), [x, y + ABOVE, z]);
        }
    }
    places
}

fn float(table: &Table, row: usize, column: &str) -> Option<f32> {
    match table.value(row, column)? {
        Value::Float(v) => Some(*v),
        Value::Int(v) => Some(f32::from_bits(*v as u32)),
        Value::Text(_) => None,
    }
}

/// How high above its point a head's middle is, and how big the head is, in the layout's points.
const LIFT: f32 = 30.0;
const SIDE: f32 = 34.0;
/// Heads this far off the picture are not drawn.
const MOST_OFF: f32 = 1.2;

/// Where a head's middle is on a layout `layout` points big.
fn centre(head: &MapHead, layout: Vec2) -> Pos2 {
    pos2((head.at[0] + 1.0) / 2.0 * layout.x, (head.at[1] + 1.0) / 2.0 * layout.y - LIFT)
}

/// Paints the heads, each a disc in its player's colour round the character's head.
pub(super) fn draw(ink: &Ink, heads: &[MapHead], layout: Vec2, faces: &Faces) {
    for head in heads.iter().filter(|head| head.at.iter().all(|v| v.abs() <= MOST_OFF)) {
        let middle = centre(head, layout);
        let radius = SIDE * 0.56;
        ink.painter.circle(middle, radius, see_through([10, 22, 60], 200), Stroke::new(2.0_f32, see_through(head.face.character.colour(), 255)));
        if let Some(icon) = faces.of(head.face) {
            ink.painter.image(icon.id(), Rect::from_center_size(middle, Vec2::splat(SIDE)), UNIT_UV, Color32::WHITE);
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::epaint::Primitive;
    use sb4_formats::bcsv::tests::build;

    use super::*;

    #[test]
    fn a_galaxys_place_is_its_point_moved_by_its_offset_and_raised() {
        let galaxies = build(
            &["StageName", "PointPosIndex", "PosOffsetX", "PosOffsetY", "PosOffsetZ"],
            &[
                vec![Value::Text("HoneyBeeKingdomGalaxy".into()), Value::Int(7), Value::Float(10.0), Value::Float(0.0), Value::Float(-5.0)],
                vec![Value::Text("NowhereGalaxy".into()), Value::Int(99), Value::Float(0.0), Value::Float(0.0), Value::Float(0.0)],
            ],
        );
        let points = build(
            &["Index", "PointPosX", "PointPosY", "PointPosZ"],
            &[
                vec![Value::Int(3), Value::Float(1.0), Value::Float(1.0), Value::Float(1.0)],
                vec![Value::Int(7), Value::Float(100.0), Value::Float(200.0), Value::Float(300.0)],
            ],
        );
        let places = galaxy_places(&Table::decode(&galaxies).unwrap(), &Table::decode(&points).unwrap());
        assert_eq!(places.get("HoneyBeeKingdomGalaxy"), Some(&[110.0, 200.0 + ABOVE, 295.0]));
        assert!(!places.contains_key("NowhereGalaxy"), "a galaxy with no point has no place");
    }

    #[test]
    fn a_map_that_is_not_in_the_files_has_no_places_and_no_one_waits_for_them() {
        want_points("WorldMap02Galaxy");
        assert!(busy() && points("WorldMap02Galaxy").is_none());
        load(Path::new("nowhere"));
        assert!(!busy());
        assert!(points("WorldMap02Galaxy").is_some_and(|places| places.is_empty()));
        assert!(points("WorldMap03Galaxy").is_none());
        *map() = Map::default();
    }

    /// The middle of what is drawn for `heads`, in the layout's points.
    fn drawn(heads: &[MapHead], layout: Vec2) -> Option<Pos2> {
        let ctx = egui::Context::default();
        let input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, layout)), ..Default::default() };
        let output = ctx.run(input, |ctx| {
            let painter = ctx.layer_painter(egui::LayerId::background());
            draw(&Ink::new(&painter, ctx), heads, layout, &Faces::default());
        });
        let mut bounds = Rect::NOTHING;
        for primitive in ctx.tessellate(output.shapes, output.pixels_per_point).iter() {
            if let Primitive::Mesh(mesh) = &primitive.primitive {
                bounds = bounds.union(mesh.calc_bounds());
            }
        }
        bounds.is_positive().then(|| bounds.center())
    }

    #[test]
    fn a_head_hangs_over_its_point_and_one_far_off_the_picture_is_left_out() {
        let layout = Vec2::new(810.0, 456.0);
        let middle = drawn(&[MapHead { at: [0.0, 0.0], face: Portrait::default() }], layout).unwrap();
        assert!((middle.x - 405.0).abs() < 1.0 && (middle.y - (228.0 - LIFT)).abs() < 1.0, "{middle:?}");
        assert!(drawn(&[MapHead { at: [1.5, 0.0], face: Portrait::default() }], layout).is_none());
    }
}
