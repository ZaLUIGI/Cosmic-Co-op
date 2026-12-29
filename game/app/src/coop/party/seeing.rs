//! Where the players are, as the party's checks see them.

use sb4_coop::PlayerState;

use super::super::Coop;

/// How far above a player's feet their middle is: where a catch is measured from.
const MIDDLE_RISE: f32 = 70.0;

/// Another player, where they are and where their middle is.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Other {
    pub id: u8,
    pub stage: String,
    pub scenario: u8,
    pub feet: [f32; 3],
    pub middle: [f32; 3],
}

/// A model's middle: its up, from its matrix (3x4, row-major), scaled out from the feet.
pub(super) fn middle(base: &[f32; 12]) -> [f32; 3] {
    let up = [base[1], base[5], base[9]];
    let length = up.iter().map(|v| v * v).sum::<f32>().sqrt();
    let up = if length.is_finite() && length > 1e-3 { up.map(|v| v / length) } else { [0.0, 1.0, 0.0] };
    [0, 1, 2].map(|row| base[row * 4 + 3] + up[row] * MIDDLE_RISE)
}

pub(super) fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

fn other(id: u8, state: &PlayerState) -> Other {
    Other {
        id,
        stage: state.stage.clone(),
        scenario: state.scenario,
        feet: [state.base[3], state.base[7], state.base[11]],
        middle: middle(&state.base),
    }
}

/// Every other player whose state is known.
pub(super) fn others(coop: &Coop) -> Vec<Other> {
    coop.players.iter().map(|(&id, state)| other(id, state)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_is_above_the_feet_along_the_models_up() {
        let level = [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0, 0.0, 1.0, 30.0];
        assert_eq!(middle(&level), [10.0, 20.0 + MIDDLE_RISE, 30.0]);
        let wall = [0.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0];
        assert_eq!(middle(&wall), [MIDDLE_RISE, 5.0, 0.0]);
        assert_eq!(middle(&[0.0; 12]), [0.0, MIDDLE_RISE, 0.0]);
    }

    #[test]
    fn distances_are_straight() {
        assert_eq!(distance([0.0, 0.0, 0.0], [3.0, 4.0, 0.0]), 5.0);
    }
}
