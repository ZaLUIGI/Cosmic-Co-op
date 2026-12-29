//! The screen the game is shown on in VR: where it stands in the seat's space, and where a
//! controller's ray meets it.
//!
//! The seat's space has its origin where the player's head was when the view was last put
//! straight (recentred), looking down -Z with +Y up, in metres. The screen's middle is straight
//! ahead, `lift` over eye height, `distance` away. A curved screen is part of an upright circle whose
//! middle is `radius` behind the screen's middle, so it bends round towards the player.

/// The screen's size and shape, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub width: f32,
    pub height: f32,
    pub distance: f32,
    /// The radius of the circle a curved screen is part of; `None` for a flat one.
    pub radius: Option<f32>,
    /// How far over eye height its middle is.
    pub lift: f32,
}

impl Screen {
    /// How far round its circle a curved screen goes, in radians.
    pub fn arc(&self) -> Option<f32> {
        self.radius.map(|r| self.width / r)
    }

    /// Where the middle of the circle a curved screen is part of lies on the Z axis.
    fn axis_z(&self, radius: f32) -> f32 {
        radius - self.distance
    }

    /// Where a ray from `origin` going along `direction` meets the screen, in picture
    /// coordinates (x right, y down, -1 to 1 across the picture), or `None` if it misses.
    pub fn hit(&self, origin: [f32; 3], direction: [f32; 3]) -> Option<[f32; 2]> {
        let [ox, oy, oz] = [origin[0], origin[1] - self.lift, origin[2]];
        let [dx, dy, dz] = direction;
        let half_height = self.height / 2.0;
        let picture = match self.radius {
            None => {
                // The plane z = -distance, met in front.
                if dz >= -1e-6 {
                    return None;
                }
                let t = (-self.distance - oz) / dz;
                if t <= 0.0 {
                    return None;
                }
                [(ox + t * dx) / (self.width / 2.0), -(oy + t * dy) / half_height]
            }
            Some(r) => {
                // The upright circle of radius r round (0, axis_z), met going forward; the part
                // of it the screen covers is centred on -Z from the circle's middle.
                let az = self.axis_z(r);
                let (px, pz) = (ox, oz - az);
                let a = dx * dx + dz * dz;
                if a < 1e-12 {
                    return None;
                }
                let b = 2.0 * (px * dx + pz * dz);
                let c = px * px + pz * pz - r * r;
                let disc = b * b - 4.0 * a * c;
                if disc < 0.0 {
                    return None;
                }
                let root = disc.sqrt();
                let half_arc = self.arc().unwrap_or(0.0) / 2.0;
                let mut found = None;
                for t in [(-b - root) / (2.0 * a), (-b + root) / (2.0 * a)] {
                    if t <= 0.0 {
                        continue;
                    }
                    let (x, z) = (px + t * dx, pz + t * dz);
                    let angle = x.atan2(-z);
                    if angle.abs() <= half_arc {
                        found = Some([angle / half_arc.max(1e-6), -(oy + t * dy) / half_height]);
                        break;
                    }
                }
                found?
            }
        };
        picture.iter().all(|v| (-1.0..=1.0).contains(v)).then_some(picture)
    }

    /// Where the screen's layer is placed: the middle of a flat screen, or of a curved one's
    /// circle.
    pub fn layer_position(&self) -> [f32; 3] {
        match self.radius {
            None => [0.0, self.lift, -self.distance],
            Some(r) => [0.0, self.lift, self.axis_z(r)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn a_flat_screen_is_met_where_the_ray_points() {
        let s = Screen { width: 4.0, height: 2.25, distance: 3.0, radius: None, lift: 0.0 };
        assert!(close(s.hit([0.0; 3], [0.0, 0.0, -1.0]).unwrap(), [0.0, 0.0]));
        // Up and right of the middle: up the screen is negative y.
        let p = s.hit([0.0; 3], [1.0, 0.5, -3.0]).unwrap();
        assert!(close(p, [0.5, -0.5 / 1.125]));
        assert_eq!(s.hit([0.0; 3], [0.0, 0.0, 1.0]), None, "behind");
        assert_eq!(s.hit([0.0; 3], [3.0, 0.0, -1.0]), None, "off the side");
    }

    #[test]
    fn a_lifted_screen_is_met_over_eye_height() {
        let s = Screen { width: 4.0, height: 2.25, distance: 3.0, radius: None, lift: 1.5 };
        assert!(close(s.hit([0.0; 3], [0.0, 0.5, -1.0]).unwrap(), [0.0, 0.0]));
        assert_eq!(s.hit([0.0; 3], [0.0, 0.0, -1.0]), None, "under it");
        assert_eq!(s.layer_position(), [0.0, 1.5, -3.0]);
    }

    #[test]
    fn a_curved_screen_is_met_on_its_arc() {
        // Around you: every point is as far away; straight ahead is the middle.
        let s = Screen { width: 3.0, height: 3.0 * 9.0 / 16.0, distance: 2.0, radius: Some(2.0), lift: 0.0 };
        assert!(close(s.hit([0.0; 3], [0.0, 0.0, -1.0]).unwrap(), [0.0, 0.0]));
        // A quarter of the arc round to the right is half way to the right edge.
        let quarter = s.arc().unwrap() / 4.0;
        let p = s.hit([0.0; 3], [quarter.sin(), 0.0, -quarter.cos()]).unwrap();
        assert!(close(p, [0.5, 0.0]));
        // Behind is past the arc's end.
        assert_eq!(s.hit([0.0; 3], [0.0, 0.0, 1.0]), None);
        // From a step back it still meets the front.
        let gentle = Screen { width: 4.0, height: 2.25, distance: 3.0, radius: Some(12.0), lift: 0.0 };
        assert!(close(gentle.hit([0.0, 0.0, 0.5], [0.0, 0.0, -1.0]).unwrap(), [0.0, 0.0]));
        assert_eq!(gentle.layer_position(), [0.0, 0.0, 9.0]);
    }
}
