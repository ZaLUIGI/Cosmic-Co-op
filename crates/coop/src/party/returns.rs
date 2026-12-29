//! What limits a player's Return in a round, and how often a claim of a catch is let through.

use super::{Phase, Role};

/// Returns a hider has in a round.
const HIDER_RETURNS: u8 = 3;
/// How long a seeker waits between returns.
const SEEKER_WAIT_MS: u64 = 5_000;
/// A hider cannot return with a seeker this close.
pub const SEEKER_REACH: f32 = 600.0;
/// How near a seeker has to be to catch, and the room the host's view of positions is given.
pub const CATCH_REACH: f32 = 190.0;
pub const CATCH_SLACK: f32 = 300.0;
/// Claims of one catch are let through this far apart, and no more of them are kept than this.
const CLAIM_GAP_MS: u64 = 1_000;
const MOST_CLAIMS: usize = 64;

/// Why a Return was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    SeekersWait,
    Again { secs: u64 },
    NoneLeft,
    NotNow,
    Unknown,
    SeekerNear,
}

impl Refusal {
    pub fn text(self) -> String {
        match self {
            Refusal::SeekersWait => "Seekers can return once Seek begins".into(),
            Refusal::Again { secs } => format!("Return again in {secs} s"),
            Refusal::NoneLeft => "No returns left this round".into(),
            Refusal::NotNow => "Can't return right now".into(),
            Refusal::Unknown => "That place isn't known yet".into(),
            Refusal::SeekerNear => "A seeker is too close to return".into(),
        }
    }
}

/// One player's returns in the round.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReturnLimits {
    used: u8,
    last_ms: Option<u64>,
}

impl ReturnLimits {
    /// A new round: the returns are back.
    pub fn reset(&mut self) {
        *self = ReturnLimits::default();
    }

    /// Hider returns left, if this player is one.
    pub fn left(&self, role: Role) -> Option<u8> {
        (role == Role::Hider).then(|| HIDER_RETURNS.saturating_sub(self.used))
    }

    /// Seconds a seeker still waits before returning again.
    pub fn wait_secs(&self, now: u64) -> u64 {
        self.last_ms.map_or(0, |at| (at + SEEKER_WAIT_MS).saturating_sub(now).div_ceil(1000))
    }

    /// Whether a return is let through now. `playing` is that the player can move: not dead, not in a scene, not carried.
    pub fn check(&self, phase: Phase, role: Role, now: u64, playing: bool, place_known: bool, seeker_near: bool) -> Result<(), Refusal> {
        match role {
            Role::Seeker if phase != Phase::Seek => return Err(Refusal::SeekersWait),
            Role::Seeker if self.wait_secs(now) > 0 => return Err(Refusal::Again { secs: self.wait_secs(now) }),
            Role::Hider if self.left(role) == Some(0) => return Err(Refusal::NoneLeft),
            _ => {}
        }
        if !playing {
            return Err(Refusal::NotNow);
        }
        if !place_known {
            return Err(Refusal::Unknown);
        }
        if role == Role::Hider && seeker_near {
            return Err(Refusal::SeekerNear);
        }
        Ok(())
    }

    /// A return happened.
    pub fn spend(&mut self, now: u64) {
        self.used = self.used.saturating_add(1);
        self.last_ms = Some(now);
    }
}

/// Whether two players stand close enough for a catch, given how far apart they are.
pub fn within_catch(distance: f32) -> bool {
    distance <= CATCH_REACH + CATCH_SLACK
}

/// The catches claimed lately, so that one cannot be claimed over and over.
#[derive(Debug, Default)]
pub struct Claims(Vec<(u8, u8, u64)>);

impl Claims {
    /// Whether this claim goes on to the host's check: a player claims only for themselves, and no pair more than once a second.
    pub fn accept(&mut self, now: u64, from: u8, hider: u8, seeker: u8) -> bool {
        if from != hider && from != seeker {
            return false;
        }
        self.0.retain(|c| now.saturating_sub(c.2) < CLAIM_GAP_MS);
        if self.0.iter().any(|c| (c.0, c.1) == (hider, seeker)) || self.0.len() >= MOST_CLAIMS {
            return false;
        }
        self.0.push((hider, seeker, now));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hider_has_three_returns() {
        let mut limits = ReturnLimits::default();
        assert_eq!(limits.left(Role::Hider), Some(3));
        for _ in 0..3 {
            assert_eq!(limits.check(Phase::Hide, Role::Hider, 0, true, true, false), Ok(()));
            limits.spend(0);
        }
        assert_eq!(limits.check(Phase::Seek, Role::Hider, 0, true, true, false), Err(Refusal::NoneLeft));
        limits.reset();
        assert_eq!(limits.left(Role::Hider), Some(3));
        assert_eq!(limits.left(Role::Seeker), None);
    }

    #[test]
    fn a_seeker_returns_in_seek_with_a_wait() {
        let mut limits = ReturnLimits::default();
        assert_eq!(limits.check(Phase::Hide, Role::Seeker, 0, true, true, false), Err(Refusal::SeekersWait));
        assert_eq!(limits.check(Phase::Seek, Role::Seeker, 0, true, true, false), Ok(()));
        limits.spend(1_000);
        assert_eq!(limits.check(Phase::Seek, Role::Seeker, 2_500, true, true, false), Err(Refusal::Again { secs: 4 }));
        assert_eq!(limits.check(Phase::Seek, Role::Seeker, 6_000, true, true, false), Ok(()));
    }

    #[test]
    fn other_refusals_and_their_words() {
        let limits = ReturnLimits::default();
        assert_eq!(limits.check(Phase::Seek, Role::Hider, 0, false, true, false), Err(Refusal::NotNow));
        assert_eq!(limits.check(Phase::Seek, Role::Hider, 0, true, false, false), Err(Refusal::Unknown));
        assert_eq!(limits.check(Phase::Seek, Role::Hider, 0, true, true, true), Err(Refusal::SeekerNear));
        assert_eq!(limits.check(Phase::Seek, Role::Seeker, 0, true, true, true), Ok(()), "a seeker is not stopped by seekers");
        assert_eq!(Refusal::Again { secs: 3 }.text(), "Return again in 3 s");
    }

    #[test]
    fn claims_are_for_oneself_and_not_repeated() {
        let mut claims = Claims::default();
        assert!(!claims.accept(0, 5, 1, 2), "a bystander cannot claim");
        assert!(claims.accept(0, 1, 1, 2));
        assert!(!claims.accept(500, 2, 1, 2), "the same pair within a second");
        assert!(claims.accept(1_500, 2, 1, 2));
        for i in 0..80u8 {
            claims.accept(1_600, i, i, 99);
        }
        assert!(claims.0.len() <= 64);
    }

    #[test]
    fn the_catch_reach() {
        assert!(within_catch(490.0) && !within_catch(491.0));
    }
}
