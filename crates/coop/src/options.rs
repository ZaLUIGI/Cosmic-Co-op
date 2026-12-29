//! The gameplay options the host decides for everyone in the session: how the stages are played and what the saves keep.

use sb4_settings::{CometMode, Gameplay, SPEEDY_TIMES};

use crate::wire::{Reader, Writer};

const COSMIC_GUIDE: u8 = 1;
const SKIP_INTROS: u8 = 2;
const SKIP_CUTSCENES: u8 = 4;
const NONSTOP_GREEN: u8 = 8;
const ODYSSEY: u8 = 16;
const POWER_UPS: u8 = 32;
const ALL_FLAGS: u8 = 63;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostOptions {
    pub cosmic_guide: bool,
    pub skip_intros: bool,
    pub skip_cutscenes: bool,
    pub nonstop_green: bool,
    pub odyssey: bool,
    pub power_up_switcher: bool,
    pub comet_mode: CometMode,
    pub speedy_time: u32,
}

impl From<&Gameplay> for HostOptions {
    fn from(gameplay: &Gameplay) -> Self {
        HostOptions {
            cosmic_guide: gameplay.cosmic_guide,
            skip_intros: gameplay.skip_intros,
            skip_cutscenes: gameplay.skip_cutscenes,
            nonstop_green: gameplay.nonstop_green,
            odyssey: gameplay.odyssey,
            power_up_switcher: gameplay.power_up_switcher,
            comet_mode: gameplay.comet_mode,
            speedy_time: gameplay.speedy_time,
        }
    }
}

impl HostOptions {
    /// Puts these in place of the same choices in `gameplay`.
    pub fn apply(&self, gameplay: &mut Gameplay) {
        gameplay.cosmic_guide = self.cosmic_guide;
        gameplay.skip_intros = self.skip_intros;
        gameplay.skip_cutscenes = self.skip_cutscenes;
        gameplay.nonstop_green = self.nonstop_green;
        gameplay.odyssey = self.odyssey;
        gameplay.power_up_switcher = self.power_up_switcher;
        gameplay.comet_mode = self.comet_mode;
        gameplay.speedy_time = self.speedy_time;
    }

    pub(crate) fn write(&self, w: &mut Writer) {
        let flag = |on: bool, bit: u8| if on { bit } else { 0 };
        w.u8(flag(self.cosmic_guide, COSMIC_GUIDE)
            | flag(self.skip_intros, SKIP_INTROS)
            | flag(self.skip_cutscenes, SKIP_CUTSCENES)
            | flag(self.nonstop_green, NONSTOP_GREEN)
            | flag(self.odyssey, ODYSSEY)
            | flag(self.power_up_switcher, POWER_UPS));
        w.u8(CometMode::ALL.iter().position(|&mode| mode == self.comet_mode).unwrap_or(0) as u8);
        w.u16(self.speedy_time as u16);
    }

    pub(crate) fn read(r: &mut Reader) -> Option<HostOptions> {
        let flags = r.u8()?;
        let comet_mode = *CometMode::ALL.get(usize::from(r.u8()?))?;
        let speedy_time = u32::from(r.u16()?);
        if flags > ALL_FLAGS || !SPEEDY_TIMES.contains(&speedy_time) {
            return None;
        }
        Some(HostOptions {
            cosmic_guide: flags & COSMIC_GUIDE != 0,
            skip_intros: flags & SKIP_INTROS != 0,
            skip_cutscenes: flags & SKIP_CUTSCENES != 0,
            nonstop_green: flags & NONSTOP_GREEN != 0,
            odyssey: flags & ODYSSEY != 0,
            power_up_switcher: flags & POWER_UPS != 0,
            comet_mode,
            speedy_time,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hosts_choices_replace_the_players_own_and_nothing_else() {
        let host = Gameplay { odyssey: true, power_up_switcher: true, comet_mode: CometMode::Both, speedy_time: 90, ..Gameplay::AS_THE_GAME };
        let mut mine = Gameplay { free_camera: true, cosmic_guide: false, ..Gameplay::AS_THE_GAME };
        HostOptions::from(&host).apply(&mut mine);
        assert_eq!(mine, Gameplay { free_camera: true, ..host });
    }

    #[test]
    fn options_come_back_from_the_wire() {
        let options = HostOptions::from(&Gameplay {
            skip_intros: true,
            nonstop_green: true,
            power_up_switcher: true,
            comet_mode: CometMode::Speedy,
            speedy_time: 600,
            ..Gameplay::AS_THE_GAME
        });
        let mut w = Writer::default();
        options.write(&mut w);
        assert_eq!(HostOptions::read(&mut Reader::new(&w.0)), Some(options));
    }
}
