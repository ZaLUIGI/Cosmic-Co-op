//! Whose voice is heard. The game plays Mario's or Luigi's; a character with recordings of their own is heard with
//! those, played over the game's sound, and another at their pitch. It is the same for the other players.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sb4_audio::oneshot::{Fader, OneShot};
use sb4_cosmic_ui::voices::{self, RATE, Saying, Voices};
use sb4_formats::jaudio::WaveInfo;
use sb4_runtime::{Cpu, Mem};
use sb4_settings::Character;

use crate::character;
use crate::coop::{is_ram, ram_word};

unsafe extern "Rust" {
    /// `JAISe::JAISeCategoryMgr_mixOut_(this, bool, parameters, activity)`: each frame of a sound effect.
    safe fn orig_fn_80593860(c: &mut Cpu);
    /// `AudSystem::switchToLuigi(this, id, handle)`: a voice that has just started becomes Luigi's if the game plays him.
    safe fn orig_fn_80079000(c: &mut Cpu);
    /// `JASBasicWaveBank::getWaveHandle(this, wave)`: 0 for one that is not loaded.
    safe fn orig_fn_8058cb00(c: &mut Cpu);
}

/// `JAISe`: the `JAISound` in it, and in that its number.
const SE_SOUND: u32 = 0x10;
const SOUND_ID: u32 = 0x18;
/// `JASSoundParams`: its size, a volume and a pitch.
const PARAMS_SIZE: u32 = 0x14;
const PARAMS_VOLUME: u32 = 0x00;
const PARAMS_PITCH: u32 = 0x08;
/// `AudSystem`: what loads the voices; in that, whose they are.
const SYSTEM_VOICES: u32 = 0x95C;
const VOICES_ARE: u32 = 0x08;
const LUIGIS: u32 = 2;
/// `JASBasicWaveBank`: its groups, followed by how many. A group: its `.aw` file's place in the disc's table, and its
/// waves, followed by how many. A wave: its details, and its number.
const BANK_GROUPS: u32 = 0x24;
const GROUP_FILE: u32 = 0x50;
const GROUP_WAVES: u32 = 0x78;
const WAVE_SIZE: u32 = 0x3C;
const WAVE_INFO: u32 = 0x04;
const WAVE_ID: u32 = 0x30;

/// Another player is heard in full this near, and not at all this much further away.
const NEAR: f32 = 500.0;
const FADES_OVER: f32 = 3500.0;
/// The game asks for a voice's wave within this time of its start.
const ASKED_WITHIN: Duration = Duration::from_millis(350);
/// Where this player's voice comes from, among the places of the others'.
const OWN: u32 = 0;

/// Another player who speaks: who they are, and where the point their sounds come from is kept.
#[derive(Clone, Copy, Debug)]
pub struct Speaker {
    pub character: Character,
    pub place: u32,
}

/// A voice of Mario's or Luigi's that the game plays.
#[derive(Clone, Copy)]
struct Playing {
    id: u32,
    /// None for this player's own.
    speaker: Option<Speaker>,
    /// A recording has started in its place.
    said: bool,
    /// It is the brother's whose voices are not loaded, and is played from the disc.
    from_disc: bool,
}

#[derive(Default)]
struct State {
    /// By their `JAISe`.
    playing: HashMap<u32, Playing>,
    /// Each speaker's last recording.
    speaking: HashMap<u32, Fader>,
    /// Voices of the other brother that have started, until the game asks for their waves.
    awaited: Vec<(Speaker, Instant)>,
    /// Waves read from the disc, by file and place in it.
    waves: HashMap<(u32, u32), Option<Arc<[f32]>>>,
    dice: u32,
    last: Option<(Character, Saying, usize)>,
}

/// The game's `files` folder, and the paths in it by their place in the disc's table.
struct Disc {
    files: PathBuf,
    paths: HashMap<usize, String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static VOICES: OnceLock<Voices> = OnceLock::new();
static DISC: OnceLock<Disc> = OnceLock::new();

/// Reads the recordings in `folder` on a thread of its own. `files` is the game's `files` folder, `table` the disc's.
pub fn start(folder: PathBuf, files: &Path, table: &[u8]) {
    let paths = sb4_disc::Fst::parse(table).map(|fst| fst.files.into_iter().map(|file| (file.entry, file.path)).collect());
    let _ = DISC.set(Disc { files: files.to_path_buf(), paths: paths.unwrap_or_default() });
    let read = move || drop(VOICES.set(Voices::read(&folder)));
    if let Err(e) = std::thread::Builder::new().name("voices".into()).spawn(read) {
        eprintln!("[voices] not read: {e}");
    }
}

fn with_state<T>(f: impl FnOnce(&mut State) -> T) -> T {
    f(STATE.lock().unwrap().get_or_insert_default())
}

/// The character says hello as they are picked.
pub fn greet(character: Character) {
    with_state(|state| state.say(character, Saying::Select, OWN, 1.0));
}

/// A sound effect has started, made by `speaker` or, without one, in this player's game.
pub fn started(sound: u32, id: u32, speaker: Option<Speaker>) {
    with_state(|state| {
        let se = sound.wrapping_sub(SE_SOUND);
        // The game has a fixed number of these and uses them again.
        state.playing.remove(&se);
        if voices::is_voice(id) {
            state.playing.insert(se, Playing::new(id, speaker));
        }
    });
}

impl Playing {
    fn new(id: u32, speaker: Option<Speaker>) -> Playing {
        Playing { id, speaker, said: false, from_disc: false }
    }
}

impl State {
    /// Plays one of the character's recordings, never the same twice in a row.
    fn say(&mut self, character: Character, saying: Saying, place: u32, level: f32) {
        let clips = VOICES.get().map_or(&[][..], |voices| voices.clips(character, saying));
        if clips.is_empty() {
            return;
        }
        if self.dice == 0 {
            self.dice = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |now| now.subsec_nanos());
        }
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let mut pick = (self.dice >> 16) as usize % clips.len();
        if self.last == Some((character, saying, pick)) {
            pick = (pick + 1) % clips.len();
        }
        self.last = Some((character, saying, pick));
        self.play(clips[pick].clone(), place, level);
    }

    /// Cuts off the speaker's last recording.
    fn play(&mut self, samples: Arc<[f32]>, place: u32, level: f32) {
        let fader = Fader::new(level);
        if let Some(last) = self.speaking.insert(place, fader.clone()) {
            last.stop();
        }
        crate::play_with_game(OneShot { samples, rate: RATE as f32, level, fader: Some(fader) });
    }

    /// A frame of a voice the game plays at `volume`. Gives the pitch it is heard at; none if it is not to be heard.
    fn hear(&mut self, mem: Mem, se: u32, id: u32, volume: f32) -> Option<f32> {
        let voice = self.playing.entry(se).or_insert(Playing::new(id, None));
        if voice.id != id {
            *voice = Playing::new(id, None);
        }
        let first = !voice.said;
        voice.said = true;
        let Playing { speaker, from_disc, .. } = *voice;
        let (character, place, level) = match speaker {
            Some(speaker) => (speaker.character, speaker.place, volume.clamp(0.0, 1.0) * nearness(mem, speaker.place)),
            None => (character::shown(), OWN, 1.0),
        };
        let saying = voices::saying_of(id).filter(|_| speaks(character));
        match saying {
            // Mario is not to be heard on Yoshi's back.
            None if character == Character::Yoshi => return None,
            None if !from_disc => return Some(character.voice_pitch()),
            Some(saying) if first && !from_disc => self.say(character, saying, place, level),
            _ if place != OWN => {
                if let Some(fader) = self.speaking.get(&place) {
                    fader.set(level);
                }
            }
            _ => {}
        }
        None
    }

    /// The speaker of a voice that has just started, if it is the brother's who is not loaded and is heard as it is.
    fn of_other_brother(&mut self, sound: u32, luigis_loaded: bool) -> Option<Speaker> {
        let voice = self.playing.get_mut(&sound.wrapping_sub(SE_SOUND))?;
        let speaker = voice.speaker?;
        let recorded = voices::saying_of(voice.id).is_some() && speaks(speaker.character);
        if recorded || speaker.character.is_luigi_underneath() == luigis_loaded {
            return None;
        }
        voice.from_disc = true;
        self.awaited.push((speaker, Instant::now()));
        Some(speaker)
    }
}

/// Whether the character has recordings.
fn speaks(character: Character) -> bool {
    VOICES.get().is_some_and(|voices| voices.has(character))
}

/// From 0 to 1, by the way from this player to a point.
fn nearness(mem: Mem, place: u32) -> f32 {
    let Some(here) = character::position(mem) else { return 1.0 };
    let away = (0..3).map(|i| (mem.rf32(place + 4 * i as u32) - here[i]).powi(2)).sum::<f32>().sqrt();
    (1.0 - (away - NEAR) / FADES_OVER).clamp(0.0, 1.0)
}

#[unsafe(no_mangle)]
pub fn hle_voice_mixed(c: &mut Cpu) {
    let (mem, se, params) = (c.mem, c.r[3], c.r[5]);
    let id = mem.r32(se + SE_SOUND + SOUND_ID);
    if !voices::is_voice(id) || !is_ram(params, PARAMS_SIZE) {
        return orig_fn_80593860(c);
    }
    let heard = with_state(|state| state.hear(mem, se, id, mem.rf32(params + PARAMS_VOLUME)));
    if heard == Some(1.0) {
        return orig_fn_80593860(c);
    }
    // The parameters are shared by all voices, so this one gets a copy.
    let sp = c.r[1];
    let own = sp - 32;
    (0..PARAMS_SIZE).step_by(4).for_each(|at| mem.w32(own + at, mem.r32(params + at)));
    match heard {
        Some(pitch) => mem.wf32(own + PARAMS_PITCH, mem.rf32(own + PARAMS_PITCH) * pitch),
        None => mem.wf32(own + PARAMS_VOLUME, 0.0),
    }
    (c.r[1], c.r[5]) = (sp - 64, own);
    orig_fn_80593860(c);
    c.r[1] = sp;
}

/// Only the voices of the brother this player has are loaded. A teammate's who has the other one is made that
/// brother's all the same: the game then asks for a wave that is not there, which is read from the disc.
#[unsafe(no_mangle)]
pub fn hle_voice_brother(c: &mut Cpu) {
    let mem = c.mem;
    let whose = mem.r32(c.r[3] + SYSTEM_VOICES) + VOICES_ARE;
    let sound = if is_ram(whose, 4) && is_ram(c.r[5], 4) { ram_word(mem, c.r[5]) } else { None };
    let Some(speaker) = sound.and_then(|sound| with_state(|state| state.of_other_brother(sound, mem.r32(whose) == LUIGIS))) else {
        return orig_fn_80079000(c);
    };
    // Mario's is what it is without this call.
    if speaker.character.is_luigi_underneath() {
        let loaded = mem.r32(whose);
        mem.w32(whose, LUIGIS);
        orig_fn_80079000(c);
        mem.w32(whose, loaded);
    }
}

#[unsafe(no_mangle)]
pub fn hle_voice_wave(c: &mut Cpu) {
    let (mem, bank, wave) = (c.mem, c.r[3], c.r[4]);
    orig_fn_8058cb00(c);
    if c.r[3] != 0 {
        return;
    }
    with_state(|state| {
        state.awaited.retain(|(_, since)| since.elapsed() < ASKED_WITHIN);
        if state.awaited.is_empty() {
            return;
        }
        let Some((file, info)) = find_wave(mem, bank, wave) else { return };
        let (speaker, _) = state.awaited.remove(0);
        let clip = state.waves.entry((file, info.offset)).or_insert_with(|| read_wave(file, &info)).clone();
        if let Some(clip) = clip {
            state.play(clip, speaker.place, nearness(mem, speaker.place));
        }
    });
}

/// A wave the bank knows of: its file's place in the disc's table, and what it is.
fn find_wave(mem: Mem, bank: u32, wave: u32) -> Option<(u32, WaveInfo)> {
    let list = |at: u32| Some((ram_word(mem, at)?, mem.r32(at + 4)));
    let (groups, count) = list(bank + BANK_GROUPS)?;
    (0..count).find_map(|i| {
        let group = ram_word(mem, groups + 4 * i)?;
        let (waves, count) = list(group + GROUP_WAVES)?;
        let found = (0..count).map(|i| waves + WAVE_SIZE * i).find(|at| is_ram(*at, WAVE_SIZE) && mem.r32(at + WAVE_ID) == wave)?;
        let at = found + WAVE_INFO;
        let info = WaveInfo {
            format: mem.r8(at),
            root_key: 0,
            sample_rate: mem.rf32(at + 0x04),
            offset: mem.r32(at + 0x08),
            length: mem.r32(at + 0x0C),
            looped: false,
            loop_start: 0,
            loop_end: 0,
            sample_count: 0,
        };
        Some((mem.r32(group + GROUP_FILE), info))
    })
}

fn read_wave(file: u32, info: &WaveInfo) -> Option<Arc<[f32]>> {
    let disc = DISC.get()?;
    let path = disc.paths.get(&(file as usize))?;
    match std::fs::read(sb4_disc::replaced(disc.files.join(path))) {
        Ok(bytes) => voices::from_disc(info, &bytes),
        Err(e) => {
            eprintln!("[voices] {path}: {e}");
            None
        }
    }
}
