//! Yoshi's own animations in the moves of Mario's that he can do when he is played. The game passes each of Mario's
//! animations on to him by name; for these moves he takes another one. Some are in the game's files and never used there.
//! The ones the game names but has no file of are ours.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use sb4_code::at;
use sb4_runtime::{Cpu, Mem};

use super::{as_mario, call, is_played, is_ram, moves, ram_word};
use crate::warp;

unsafe extern "Rust" {
    /// `MarioAccess::changeAnimationE(name, next)`: things that hold Mario give him an animation by its file.
    safe fn orig_fn_803b6210(c: &mut Cpu);
    /// `Yoshi`: he takes the animation of that name.
    safe fn orig_fn_8040eda0(c: &mut Cpu);
    /// `Yoshi`: he stops the animation of that name, or any if there is none, and goes back to what he does at rest.
    safe fn orig_fn_8040ede0(c: &mut Cpu);
    /// `XanimePlayer::changeTrackWeight(this, track, weight)`.
    safe fn orig_fn_8006da80(c: &mut Cpu);
    /// The animations a `LiveActor` has: a pointer to them is at `ACTOR_ANIMATIONS` in this.
    safe fn fn_80031cd0(c: &mut Cpu);
    /// The animation of that name in them, or none.
    safe fn fn_804cb2a0(c: &mut Cpu);
    /// `XanimeResourceTable::getGroupInfo(this, name)`.
    safe fn fn_8006e570(c: &mut Cpu);
    /// `J3DAnmLoaderDataBase::load(file, flag)`.
    safe fn fn_80538e30(c: &mut Cpu);
    /// `operator new(size, heap, align)`.
    safe fn fn_80501860(c: &mut Cpu);
    /// `MR::getSceneHeapGDDR3()`: the larger of a scene's two.
    safe fn fn_80040db0(c: &mut Cpu);
    /// Yoshi's hand set: puts the models that take other shapes away, for the hands of his body.
    safe fn fn_8040b670(c: &mut Cpu);
    /// `ScenarioStarter::exeRailMove(this)`.
    safe fn orig_fn_80142e20(c: &mut Cpu);
    /// `MR::isStageFileSelect()`, which has the title too.
    safe fn fn_80056830(c: &mut Cpu);
}

/// The game's names, in Shift JIS, for Mario's third jump, a fall, a landing, and what all he does on a tube slide
/// starts with.
const THIRD_JUMP: &[u8] = b"\x83\x57\x83\x83\x83\x93\x83\x76\x43";
const FALL: &[u8] = b"\x97\x8E\x89\xBA";
/// How the names end of what he does of himself without a rider.
const ALONE: &[u8] = b"\x81\x69\x82\x6D\x82\x90\x82\x83\x81\x6A";
/// The one in which Mario gets on him.
const GETS_ON: &[u8] = b"\x83\x88\x83\x62\x83\x56\x81\x5B\x8F\xE6\x8E\xD4\0";
/// The longest of the game's names for animations.
const LONGEST_NAME: u32 = 64;
const LANDING: &[u8] = b"\x92\x85\x92\x6E";
const TUBE_SLIDE: &[u8] = b"\x83\x60\x83\x85\x81\x5B\x83\x75\x83\x58\x83\x89\x83\x43\x83\x5F\x81\x5B";

/// Where the game has the names of Yoshi's: a fall, a turn over, a backflip and its landing, a leap, a spin in the air,
/// and holding on to a wall, sliding down it and a kick off it.
const FALLS: u32 = at(0x806E_0408);
const TURN_OVER: u32 = at(0x806D_FEC8);
const BACK_FLIP: u32 = at(0x806D_FD1C);
const BACK_FLIP_LANDING: u32 = at(0x806D_FFB0);
const LEAP: u32 = at(0x806E_1DE8);
const SPINS: u32 = at(0x806E_18B0);
const HOLDS_WALL: u32 = at(0x806E_054C);
const SLIDES_ON_WALL: u32 = at(0x806E_0530);
const KICKS_OFF_WALL: u32 = at(0x806E_0514);
/// Taking hold of a ledge from below and from above, hanging there, pulling himself up on flat ground and on a slope, and
/// about to jump up from there and doing it.
const GRABS_LEDGE: u32 = at(0x806E_0C64);
const DROPS_TO_LEDGE: u32 = at(0x806E_0CD8);
const HANGS_ON_LEDGE: u32 = at(0x806E_0C88);
const GOES_UP_LEDGE: u32 = at(0x806E_0CA8);
const GOES_UP_SLOPE: u32 = at(0x806E_0CC4);
const GATHERS_ON_LEDGE: u32 = at(0x806E_018C);
const LEAPS_FROM_LEDGE: u32 = at(0x806E_01C0);
/// What the game named for Yoshi in Mario's suits and never made. In a suit he is given other names (`IN_SUIT`), so
/// these are free for what he does in Mario's place: flying with one, lent to poles; a dive, lent to the Spin Drill;
/// hanging from a hook, and running.
const HANGS_ON_POLE: u32 = at(0x806E_0484);
const CLIMBS_POLE: u32 = at(0x806E_0438);
/// Also lent to poles: more of that suit, and jumps while surfing. Taking hold, sliding down and going round; on top,
/// getting up on his hands, standing and turning on them, getting down again; and the leap from there.
const GRABS_POLE: u32 = at(0x806E_0410);
const SLIDES_ON_POLE: u32 = at(0x806E_0458);
const TURNS_ON_POLE: u32 = at(0x806E_04A8);
const GETS_ON_TOP: u32 = at(0x806E_04C8);
const STANDS_ON_TOP: u32 = at(0x806E_04EC);
const TURNS_ON_TOP: u32 = at(0x806E_1A6C);
const GETS_OFF_TOP: u32 = at(0x806E_1A90);
const LEAPS_FROM_TOP: u32 = at(0x806E_1ABC);
const DIVE_STARTS: u32 = at(0x806E_00D8);
const DIVES: u32 = at(0x806E_0110);
const DIVE_ENDS: u32 = at(0x806E_013C);
const HANGS_ON_HOOK: u32 = at(0x806E_1BFC);
const RUNS: u32 = at(0x806E_07C0);
/// Lent to vines: what he would do as a bee.
const VINE_HANG: u32 = at(0x806E_0248);
const VINE_FRONT_START: u32 = at(0x806E_0228);
const VINE_FRONT_END: u32 = at(0x806E_026C);
const VINE_BACK_START: u32 = at(0x806E_0290);
const VINE_BACK_END: u32 = at(0x806E_02B0);
const VINE_OFF_FRONT: u32 = at(0x806E_0344);
const VINE_OFF_BACK: u32 = at(0x806E_0374);
/// Lent to tube slides and to flying to a galaxy: the same, and tennis.
const TUBE_SIT: u32 = at(0x806E_01E8);
const TUBE_LAND: u32 = at(0x806E_1798);
const TUBE_BUMP: u32 = at(0x806E_17C0);
const TUBE_HURT: u32 = at(0x806E_17E8);
const TUBE_TUMBLE: u32 = at(0x806E_1810);
const FLIES: u32 = at(0x806E_1838);
/// What he does in a suit: jumps, landing, and a spin on the ground. The three parts of a ground pound have no
/// file: he turns over once and falls as he was.
const JUMPS: u32 = at(0x806D_FCD0);
/// Lent to a Spring's hops and to its high bounce, and to a Bee's flight: spins on fire, and before a run on fire.
const HOPS: u32 = at(0x806E_0C30);
const BOUNCES_HIGH: u32 = at(0x806E_0C50);
const FLIES_AS_BEE: u32 = at(0x806E_147C);
/// A throw of fire, in the place of his spin.
const THROWS_FIRE: u32 = at(0x806E_0C04);
const GROUND_SPIN: &[u8] = b"\x92\x6E\x8F\xE3\x82\xD0\x82\xCB\x82\xE8";
/// Skating: gliding on, a push with each leg, from one to the other, the same backwards, and a turn.
const GLIDES: u32 = at(0x806E_0824);
const PUSHES_LEFT: u32 = at(0x806E_0834);
const PUSHES_RIGHT: u32 = at(0x806E_084C);
const TO_LEFT: u32 = at(0x806E_0864);
const TO_RIGHT: u32 = at(0x806E_0884);
const LEFT_BACKWARDS: u32 = at(0x806E_08A4);
const RIGHT_BACKWARDS: u32 = at(0x806E_08C0);
const TURNS_ON_ICE: u32 = at(0x806E_08E0);
const JUMPS_AGAIN: u32 = at(0x806D_FCE8);
const LANDS: u32 = at(0x806D_FF78);
const POUND_STARTS: u32 = at(0x806E_0028);
const POUNDS: u32 = at(0x806E_0050);
const SPINS_ON_GROUND: u32 = at(0x806E_18C8);
/// Lent to a Boo's hover and drift, and to a flight: spins and a jump on ice.
const HOVERS: u32 = at(0x806E_18E8);
const DRIFTS_ALONG: u32 = at(0x806E_1908);
const FLIES_FREE: u32 = at(0x806E_19D4);
/// Lent to a Boo's shake: crawling as a bee.
const VANISHES: u32 = at(0x806E_02FC);
/// Lent to leaving the ship for a galaxy and for a boss of each kind: more of the bee.
const LEAVES_FOR_GALAXY: u32 = at(0x806E_02D4);
const LEAVES_FOR_BOSS_1: u32 = at(0x806E_0320);
const LEAVES_FOR_BOSS_2: u32 = at(0x806E_0398);
const LEAVES_FOR_BOSS_3: u32 = at(0x806E_03C4);
const IN_PLACE_OF_LEAVING: [(&[u8], u32); 3] =
    [(b"DemoIntoBossLv1", LEAVES_FOR_BOSS_1), (b"DemoIntoBossLv2", LEAVES_FOR_BOSS_2), (b"DemoIntoBossLv3", LEAVES_FOR_BOSS_3)];
/// The two ways to land where a stage starts.
const DROPS_IN: u32 = at(0x806E_2260);
const LANDS_IN: u32 = at(0x806E_2288);
const STANDS: u32 = at(0x806D_D5D4);

/// What Yoshi does until the game wants something else of him than a fall, and how he lands from it.
#[derive(Clone, Copy, PartialEq)]
pub struct Motion {
    name: u32,
    landing: Option<u32>,
}

pub const BACKFLIP: Motion = Motion { name: BACK_FLIP, landing: Some(BACK_FLIP_LANDING) };
pub const LONG_JUMP: Motion = Motion { name: LEAP, landing: None };
pub const FLIGHT: Motion = Motion { name: FLIES, landing: None };
const HOVER: Motion = Motion { name: HOVERS, landing: None };
const DRIFT: Motion = Motion { name: DRIFTS_ALONG, landing: None };
const VANISH: Motion = Motion { name: VANISHES, landing: None };

/// What Yoshi does in Mario's place, by how the file of Mario's animation is called. The first that fits counts, and
/// with none he falls.
const IN_PLACE_OF: [(&[u8], Option<u32>); 45] = [
    (b"TreeClimbStart", Some(GRABS_POLE)),
    (b"TreeClimb", Some(CLIMBS_POLE)),
    (b"TreeFall", Some(SLIDES_ON_POLE)),
    (b"TreeHandstandStart", Some(GETS_ON_TOP)),
    (b"TreeHandstandWait", Some(STANDS_ON_TOP)),
    (b"TreeHandstandTurn", Some(TURNS_ON_TOP)),
    (b"TreeHandstandEnd", Some(GETS_OFF_TOP)),
    (b"TreeHandStandJump", Some(LEAPS_FROM_TOP)),
    (b"Tree", Some(HANGS_ON_POLE)),
    (b"ClimbTurn", Some(TURNS_ON_POLE)),
    (b"WallJump\0", Some(KICKS_OFF_WALL)),
    (b"SquarePoleStart", Some(GRABS_POLE)),
    (b"SquarePoleClimb", Some(CLIMBS_POLE)),
    (b"SquarePoleFall", Some(SLIDES_ON_POLE)),
    (b"SquarePoleTurn", Some(TURNS_ON_POLE)),
    (b"SquarePole180Turn", Some(TURNS_ON_POLE)),
    (b"SquarePole", Some(HANGS_ON_POLE)),
    (b"GrowPlantJump", None),
    (b"GrowPlant", Some(HANGS_ON_POLE)),
    (b"SwingRopeSpin", None),
    (b"SwingRope", Some(HANGS_ON_POLE)),
    (b"TrapezeBackSpin", Some(VINE_OFF_BACK)),
    (b"TrapezeFrontSpin", Some(VINE_OFF_FRONT)),
    (b"TrapezeSwingFrontStart", Some(VINE_FRONT_START)),
    (b"TrapezeSwingFrontEnd", Some(VINE_FRONT_END)),
    (b"TrapezeSwingBackStart", Some(VINE_BACK_START)),
    (b"TrapezeSwingBackEnd", Some(VINE_BACK_END)),
    (b"Trapeze", Some(VINE_HANG)),
    (b"PlantSliderJump", None),
    (b"PlantSlider", Some(HANGS_ON_HOOK)),
    (b"TubeSlideJump", None),
    (b"TubeSlideDamageLand", Some(TUBE_TUMBLE)),
    (b"TubeSlideDamage", Some(TUBE_HURT)),
    (b"TubeSlide", Some(TUBE_SIT)),
    (b"Spin\0", Some(SPINS)),
    (b"DrillDiveStart", Some(DIVE_STARTS)),
    (b"DrillDiveEnd", Some(DIVE_ENDS)),
    (b"DrillDive", Some(DIVES)),
    (b"BallRun", Some(RUNS)),
    (b"BallWalk", Some(RUNS)),
    (b"BallRoll", Some(RUNS)),
    (b"ResultFly", Some(FLIES)),
    (b"DemoTitle", Some(FLIES)),
    (b"Land\0", Some(LANDS_IN)),
    (b"ResultWait", Some(STANDS)),
];

/// What he does in a suit, by how the name of Mario's animation starts. The first that fits counts.
#[rustfmt::skip]
const IN_SUIT: [(&[u8], u32); 34] = [
    // ハチ飛行中無入力
    (b"\x83\x6E\x83\x60\x94\xF2\x8D\x73\x92\x86\x96\xB3\x93\xFC\x97\xCD", FLIES_AS_BEE),
    // ハチ飛行中
    (b"\x83\x6E\x83\x60\x94\xF2\x8D\x73\x92\x86", FLIES_AS_BEE),
    // ハチジャンプ
    (b"\x83\x6E\x83\x60\x83\x57\x83\x83\x83\x93\x83\x76", JUMPS),
    // ハチ壁ジャンプ
    (b"\x83\x6E\x83\x60\x95\xC7\x83\x57\x83\x83\x83\x93\x83\x76", KICKS_OFF_WALL),
    // ハチ壁
    (b"\x83\x6E\x83\x60\x95\xC7", HOLDS_WALL),
    // ハチ花
    (b"\x83\x6E\x83\x60\x89\xD4", HOLDS_WALL),
    // ハチ匍匐着地
    (b"\x83\x6E\x83\x60\x99\xB3\x99\xB4\x92\x85\x92\x6E", LANDS),
    // ハチ匍匐
    (b"\x83\x6E\x83\x60\x99\xB3\x99\xB4", STANDS),
    // ハチヒップドロップ開始
    (b"\x83\x6E\x83\x60\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76\x8A\x4A\x8E\x6E", POUND_STARTS),
    // ハチヒップドロップ着地
    (b"\x83\x6E\x83\x60\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76\x92\x85\x92\x6E", LANDS),
    // ハチヒップドロップ壁着地
    (b"\x83\x6E\x83\x60\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76\x95\xC7\x92\x85\x92\x6E", LANDS),
    // ハチヒップドロップ
    (b"\x83\x6E\x83\x60\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76", POUNDS),
    // ハチスピン空中
    (b"\x83\x6E\x83\x60\x83\x58\x83\x73\x83\x93\x8B\xF3\x92\x86", SPINS),
    // ハチスピン
    (b"\x83\x6E\x83\x60\x83\x58\x83\x73\x83\x93", SPINS_ON_GROUND),
    // 雲スピン空中
    (b"\x89\x5F\x83\x58\x83\x73\x83\x93\x8B\xF3\x92\x86", SPINS),
    // フーファイタースピン
    (b"\x83\x74\x81\x5B\x83\x74\x83\x40\x83\x43\x83\x5E\x81\x5B\x83\x58\x83\x73\x83\x93", SPINS),
    // フーファイター着地
    (b"\x83\x74\x81\x5B\x83\x74\x83\x40\x83\x43\x83\x5E\x81\x5B\x92\x85\x92\x6E", LANDS),
    // フーファイター解除
    (b"\x83\x74\x81\x5B\x83\x74\x83\x40\x83\x43\x83\x5E\x81\x5B\x89\xF0\x8F\x9C", FALLS),
    // フーファイター
    (b"\x83\x74\x81\x5B\x83\x74\x83\x40\x83\x43\x83\x5E\x81\x5B", FLIES_FREE),
    // アイスひねり空中
    (b"\x83\x41\x83\x43\x83\x58\x82\xD0\x82\xCB\x82\xE8\x8B\xF3\x92\x86", SPINS),
    // アイスひねり
    (b"\x83\x41\x83\x43\x83\x58\x82\xD0\x82\xCB\x82\xE8", SPINS_ON_GROUND),
    // スケートアクセルジャンプ
    (b"\x83\x58\x83\x50\x81\x5B\x83\x67\x83\x41\x83\x4E\x83\x5A\x83\x8B\x83\x57\x83\x83\x83\x93\x83\x76", TURN_OVER),
    // スケートジャンプ
    (b"\x83\x58\x83\x50\x81\x5B\x83\x67\x83\x57\x83\x83\x83\x93\x83\x76", JUMPS_AGAIN),
    // スケート着地
    (b"\x83\x58\x83\x50\x81\x5B\x83\x67\x92\x85\x92\x6E", LANDS),
    // ホッパー壁ジャンプ
    (b"\x83\x7A\x83\x62\x83\x70\x81\x5B\x95\xC7\x83\x57\x83\x83\x83\x93\x83\x76", KICKS_OFF_WALL),
    // ホッパーハイジャンプ
    (b"\x83\x7A\x83\x62\x83\x70\x81\x5B\x83\x6E\x83\x43\x83\x57\x83\x83\x83\x93\x83\x76", BOUNCES_HIGH),
    // ホッパー
    (b"\x83\x7A\x83\x62\x83\x70\x81\x5B", HOPS),
    // ヒップドロップ開始
    (b"\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76\x8A\x4A\x8E\x6E", POUND_STARTS),
    // ヒップドロップ着地
    (b"\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76\x92\x85\x92\x6E", LANDS),
    // ヒップドロップ
    (b"\x83\x71\x83\x62\x83\x76\x83\x68\x83\x8D\x83\x62\x83\x76", POUNDS),
    // 幅とび着地
    (b"\x95\x9D\x82\xC6\x82\xD1\x92\x85\x92\x6E", LANDS),
    // 幅とび
    (b"\x95\x9D\x82\xC6\x82\xD1", LEAP),
    // しゃがみジャンプ着地
    (b"\x82\xB5\x82\xE1\x82\xAA\x82\xDD\x83\x57\x83\x83\x83\x93\x83\x76\x92\x85\x92\x6E", BACK_FLIP_LANDING),
    // しゃがみジャンプ
    (b"\x82\xB5\x82\xE1\x82\xAA\x82\xDD\x83\x57\x83\x83\x83\x93\x83\x76", BACK_FLIP),
];
/// Those he keeps to while the game wants him to fall.
const IN_FLIGHT: [u32; 5] = [FLIES_AS_BEE, FLIES_FREE, HOPS, BOUNCES_HIGH, LEAP];
/// Of these, the ones that begin anew each time.
const ANEW: [u32; 3] = [HOPS, BOUNCES_HIGH, LEAP];
/// A Boo leans into his way from this speed on.
const DRIFTS: f32 = 4.0;
/// The shake of a Boo, as long as Mario's.
const SHAKE_LASTS: u64 = 89;
/// For this many frames: the speed of the suit he had before is there for one.
const DRIFTS_FOR: u32 = 4;

/// What he does on a tube slide, by how the name of Mario's animation goes on. The first that fits counts.
const ON_TUBE: [(&[u8], u32); 5] = [
    (b"\x83\x5F\x83\x81\x81\x5B\x83\x57\x92\x85\x92\x6E", TUBE_TUMBLE),
    (b"\x83\x5F\x83\x81\x81\x5B\x83\x57", TUBE_HURT),
    (b"\x95\xC7\x83\x71\x83\x62\x83\x67", TUBE_BUMP),
    (b"\x92\x85\x92\x6E", TUBE_LAND),
    (b"", TUBE_SIT),
];

/// One of our animations, in the game's own format, and the frames in which Yoshi goes over to it.
struct Ours {
    name: u32,
    file: &'static [u8],
    blends: u32,
}

macro_rules! ours {
    ($($name:ident $file:literal $blends:literal,)*) => {
        &[$(Ours { name: $name, file: include_bytes!(concat!("motions/", $file, ".bck")), blends: $blends }),*]
    };
}

const OURS: &[Ours] = ours![
    HOLDS_WALL "wall_hold" 3,
    SLIDES_ON_WALL "wall_slide" 5,
    KICKS_OFF_WALL "wall_kick" 2,
    GRABS_LEDGE "ledge_grab" 3,
    DROPS_TO_LEDGE "ledge_grab" 8,
    HANGS_ON_LEDGE "ledge_hang" 6,
    GOES_UP_LEDGE "ledge_climb" 3,
    GOES_UP_SLOPE "ledge_climb" 3,
    GATHERS_ON_LEDGE "ledge_hang" 3,
    LEAPS_FROM_LEDGE "ledge_spring" 3,
    HANGS_ON_POLE "pole_hold" 8,
    CLIMBS_POLE "pole_climb" 6,
    GRABS_POLE "pole_grab" 3,
    SLIDES_ON_POLE "pole_slide" 5,
    TURNS_ON_POLE "pole_turn" 5,
    GETS_ON_TOP "pole_top_up" 4,
    STANDS_ON_TOP "pole_top_wait" 5,
    TURNS_ON_TOP "pole_top_turn" 5,
    GETS_OFF_TOP "pole_top_down" 4,
    LEAPS_FROM_TOP "pole_leap" 2,
    DIVE_STARTS "drill_dive_start" 4,
    DIVES "drill_dive" 4,
    DIVE_ENDS "drill_dive_end" 4,
    VINE_HANG "vine_hang" 8,
    VINE_FRONT_START "vine_front_start" 8,
    VINE_FRONT_END "vine_front_end" 6,
    VINE_BACK_START "vine_back_start" 6,
    VINE_BACK_END "vine_back_end" 6,
    VINE_OFF_FRONT "vine_off_front" 4,
    VINE_OFF_BACK "vine_off_back" 4,
    TUBE_SIT "tube_sit" 8,
    TUBE_LAND "tube_land" 3,
    TUBE_BUMP "tube_bump" 3,
    TUBE_HURT "tube_hurt" 4,
    TUBE_TUMBLE "tube_tumble" 3,
    FLIES "fly_in" 8,
    DROPS_IN "drop_in" 4,
    LANDS_IN "land_in" 4,
    HOVERS "boo_hover" 10,
    DRIFTS_ALONG "boo_drift" 10,
    VANISHES "boo_shake" 2,
    LEAVES_FOR_GALAXY "leave_galaxy" 0,
    LEAVES_FOR_BOSS_1 "leave_boss_1" 0,
    LEAVES_FOR_BOSS_2 "leave_boss_2" 0,
    LEAVES_FOR_BOSS_3 "leave_boss_3" 0,
    FLIES_FREE "suit_fly" 8,
    FLIES_AS_BEE "bee_fly" 8,
    HOPS "spring_hop" 2,
    BOUNCES_HIGH "spring_high" 2,
    THROWS_FIRE "fire_throw" 2,
    GLIDES "skate_coast" 8,
    PUSHES_LEFT "skate_left" 5,
    PUSHES_RIGHT "skate_right" 5,
    TO_LEFT "skate_to_left" 4,
    TO_RIGHT "skate_to_right" 4,
    LEFT_BACKWARDS "skate_back_left" 5,
    RIGHT_BACKWARDS "skate_back_right" 5,
    TURNS_ON_ICE "skate_turn" 4,
];
/// Sitting, with leans to the left and the right: the slide mixes the three as he is steered.
const LEANS: [&[u8]; 2] = [include_bytes!("motions/tube_left.bck"), include_bytes!("motions/tube_right.bck")];
/// Throwing fire as he walks and as he runs: mixed as his gaits are, with the throw he does as he stands.
const THROWS: [&[u8]; 2] = [include_bytes!("motions/fire_throw_walk.bck"), include_bytes!("motions/fire_throw_run.bck")];

/// The speeds at which he only walks and only runs.
const WALKS_AT: f32 = 7.0;
const RUNS_AT: f32 = 12.0;

/// The title lays him flat along his way, where an arrival keeps him upright.
const TITLE_FLIGHT: &[u8] = include_bytes!("motions/title_fly.bck");

/// `Yoshi`: his hand set.
const HANDS: u32 = 0x100;
/// `Yoshi`: his animation player; in that, what it plays, and its table.
pub const PLAYER: u32 = 0x98;
pub const PLAYER_GROUP: u32 = 0x60;
const PLAYER_TABLE: u32 = 0x70;
/// `XanimeGroupInfo`: its speed, how it is gone over to, its last frame, whether it loops, how many animations it mixes,
/// these, and how much of each.
const GROUP_SPEED: u32 = 0x04;
const GROUP_BLENDS: u32 = 0x08;
const GROUP_END: u32 = 0x10;
const GROUP_LOOPS: u32 = 0x18;
pub const GROUP_MIXES: u32 = 0x1C;
pub const GROUP_ANIMATION: u32 = 0x20;
const GROUP_PARTS: u32 = 0x30;
/// `J3DAnmTransform`: whether it loops (u8), and how many frames it has (u16).
const ANIMATION_LOOPS: u32 = 0x04;
const ANIMATION_FRAMES: u32 = 0x06;
const ACTOR_ANIMATIONS: u32 = 0x04;
/// The game's files start at a multiple of this.
const FILE_ALIGN: u32 = 32;

/// How many frames a Boo has been that fast.
static DRIFTED: AtomicU32 = AtomicU32::new(0);
/// How he is about to leave the ship.
static LEAVING: Mutex<Option<u32>> = Mutex::new(None);
/// The last frame in which the game flew him to where the stage starts.
static FLIES_IN_AT: AtomicU64 = AtomicU64::new(0);
static HAS_VANISHED: AtomicBool = AtomicBool::new(false);
static SHAKEN_AT: AtomicU64 = AtomicU64::new(0);
static NOW: Mutex<Option<Motion>> = Mutex::new(None);
/// The frame at which the animation Mario was given would end, had he played it. None for one that goes round.
static ENDS_AT: Mutex<Option<u64>> = Mutex::new(None);
/// Our animations as the game has loaded them for this scene.
static LOADED: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn forget() {
    *NOW.lock().unwrap() = None;
}

pub fn is_in_flight() -> bool {
    NOW.lock().unwrap().is_some_and(|now| now.name == FLIES_FREE)
}

/// Once in each scene, whose memory they are in.
pub fn load(c: &mut Cpu) {
    let at_title = is_at_title(c);
    let file_of = |ours: &Ours| if at_title && ours.name == FLIES { TITLE_FLIGHT } else { ours.file };
    let files = OURS.iter().map(file_of).chain(LEANS).chain(THROWS);
    let loaded = files
        .map(|bytes| load_file(c, bytes))
        .collect();
    *LOADED.lock().unwrap() = loaded;
    as_mario::load(c);
}

/// The animation as the game has loaded it, for as long as the scene lasts.
pub fn load_file(c: &mut Cpu, bytes: &[u8]) -> u32 {
    let heap = call(c, fn_80040db0, &[]);
    let file = call(c, fn_80501860, &[bytes.len() as u32, heap, FILE_ALIGN]);
    c.mem.write_bytes(file, bytes);
    call(c, fn_80538e30, &[file, 0])
}

/// The group of that name in a player's table.
pub fn group_of(c: &mut Cpu, player: u32, name: u32) -> Option<u32> {
    let table = ram_word(c.mem, player + PLAYER_TABLE)?;
    Some(call(c, fn_8006e570, &[table, name])).filter(|&group| is_ram(group, 0x48))
}

/// Gives the names their animations: the game has left the places empty.
fn fill_in(c: &mut Cpu, yoshi: u32) {
    let mem = c.mem;
    let loaded = LOADED.lock().unwrap().clone();
    let Some(player) = ram_word(mem, yoshi + PLAYER) else { return };
    as_mario::fill_in(c, player);
    for (ours, &animation) in OURS.iter().zip(&loaded) {
        let Some(group) = group_of(c, player, ours.name).filter(|_| is_ram(animation, 8)) else { continue };
        let (leans, throws) = loaded[OURS.len()..].split_at(LEANS.len());
        let (parts, whole) = match ours.name {
            TUBE_SIT => (vec![animation, leans[0], leans[1]], 0),
            THROWS_FIRE => (vec![throws[0], throws[0], throws[1], animation], 3),
            _ => (vec![animation], 0),
        };
        if !set_up(mem, group, ours.blends, &parts, whole) {
            // They are filled in together.
            return;
        }
    }
}

/// Has the group mix these, the `whole` one in full until the game says otherwise. False if it does already.
pub fn set_up(mem: Mem, group: u32, blends: u32, parts: &[u32], whole: usize) -> bool {
    let animation = parts[whole];
    if mem.r32(group + GROUP_ANIMATION + 4 * whole as u32) == animation {
        return false;
    }
    mem.wf32(group + GROUP_SPEED, 1.0);
    mem.w32(group + GROUP_BLENDS, blends);
    mem.wf32(group + GROUP_END, f32::from(mem.r16(animation + ANIMATION_FRAMES)));
    mem.w32(group + GROUP_LOOPS, mem.r8(animation + ANIMATION_LOOPS).into());
    mem.w8(group + GROUP_MIXES, parts.len() as u8);
    for (i, &part) in (0..).zip(parts) {
        mem.w32(group + GROUP_ANIMATION + 4 * i, part);
        mem.wf32(group + GROUP_PARTS + 4 * i, if i == whole as u32 { 1.0 } else { 0.0 });
    }
    true
}

pub fn start(c: &mut Cpu, yoshi: u32, motion: Motion) {
    fill_in(c, yoshi);
    *NOW.lock().unwrap() = Some(motion);
    call(c, orig_fn_8040eda0, &[yoshi, motion.name]);
}

/// Throwing fire he goes on as fast as he was.
pub fn mix_throw(c: &mut Cpu, yoshi: u32, speed: f32) {
    let Some(player) = ram_word(c.mem, yoshi + PLAYER).filter(|_| super::powers::is_fire()) else { return };
    if group_of(c, player, THROWS_FIRE) != ram_word(c.mem, player + PLAYER_GROUP) {
        return;
    }
    let runs = ((speed - WALKS_AT) / (RUNS_AT - WALKS_AT)).clamp(0.0, 1.0);
    let stands = (1.0 - speed / WALKS_AT).clamp(0.0, 1.0);
    for (track, weight) in (0..).zip([0.0, 1.0 - runs - stands, runs, stands]) {
        c.f[1].0 = weight.into();
        call(c, orig_fn_8006da80, &[player, track]);
    }
}

/// Yoshi is to leave the ship as Mario does in the animation of that name. He flies along the same way, and the camera
/// goes with it.
pub fn leaves(mem: Mem, name: u32) {
    let way = IN_PLACE_OF_LEAVING.iter().find(|(wanted, _)| starts_with(mem, name, wanted)).map_or(LEAVES_FOR_GALAXY, |&(_, way)| way);
    *LEAVING.lock().unwrap() = Some(way);
}

pub fn leave(c: &mut Cpu, yoshi: u32) {
    let way = LEAVING.lock().unwrap().take();
    if let Some(name) = way {
        start(c, yoshi, Motion { name, landing: None });
    }
}

/// Ends the motion in the air.
pub fn end(c: &mut Cpu, yoshi: u32) {
    forget();
    call(c, orig_fn_8040eda0, &[yoshi, FALLS]);
}

/// Whether the game is flying him out of the ship, or to where the stage starts.
fn travels() -> bool {
    super::is_ship() || warp::frame() <= FLIES_IN_AT.load(Ordering::Relaxed) + 1
}

/// The game knows of no Yoshi here: it moves Mario alone, and Yoshi would stand in the air.
#[unsafe(no_mangle)]
pub fn hle_yoshi_flies_in(c: &mut Cpu) {
    orig_fn_80142e20(c);
    let Some(yoshi) = super::played(c.mem) else { return };
    FLIES_IN_AT.store(warp::frame(), Ordering::Relaxed);
    if *NOW.lock().unwrap() != Some(FLIGHT) {
        start(c, yoshi, FLIGHT);
    }
}

/// He is on the ground: also where he comes back to life, which is no flight.
pub fn end_flight(c: &mut Cpu, yoshi: u32) {
    // The title has no ground, and says he is on it.
    if *NOW.lock().unwrap() == Some(FLIGHT) && !travels() && !is_at_title(c) {
        forget();
        call(c, orig_fn_8040ede0, &[yoshi, FLIES]);
    }
}

/// The title draws the models of his hands black, so he has the ones of his body there.
pub fn plain_hands(c: &mut Cpu, yoshi: u32) {
    if let Some(hands) = ram_word(c.mem, yoshi + HANDS).filter(|_| is_played() && is_at_title(c)) {
        call(c, fn_8040b670, &[hands]);
    }
}

pub fn is_at_title(c: &mut Cpu) -> bool {
    super::is_true(c, fn_80056830, &[])
}

/// What he does in the air once a pole or the like has let him go.
const LET_GO: [u32; 5] = [VINE_OFF_FRONT, VINE_OFF_BACK, SPINS, LEAPS_FROM_TOP, KICKS_OFF_WALL];

/// Whether a pole or the like has him.
fn is_held() -> bool {
    let now = NOW.lock().unwrap().filter(|now| !LET_GO.contains(&now.name));
    now.is_some_and(|now| IN_PLACE_OF.iter().any(|&(_, name)| name == Some(now.name)))
}

/// A pole goes on once Mario's animation has ended, but on Yoshi's back he plays none. The answer is for the animation
/// he was given.
pub fn has_ended(mem: Mem, actor: u32) -> Option<bool> {
    if !is_held() || super::rider(mem) != Some(actor) {
        return None;
    }
    Some(ENDS_AT.lock().unwrap().is_some_and(|end| warp::frame() > end))
}

fn end_of(c: &mut Cpu, name: u32) -> Option<u64> {
    let animations = call(c, fn_80031cd0, &[super::state().actor]);
    let table = ram_word(c.mem, animations + ACTOR_ANIMATIONS)?;
    let animation = Some(call(c, fn_804cb2a0, &[table, name])).filter(|&animation| is_ram(animation, 8))?;
    let goes_round = c.mem.r8(animation + ANIMATION_LOOPS) == 2;
    (!goes_round).then(|| warp::frame() + u64::from(c.mem.r16(animation + ANIMATION_FRAMES)))
}

pub fn starts_with(mem: Mem, name: u32, start: &[u8]) -> bool {
    is_ram(name, start.len() as u32) && (0..).zip(start).all(|(i, &letter)| mem.r8(name + i) == letter)
}

/// The poles, ropes, slides and drills that Mario is on take no notice of Yoshi, whether he is ridden or stands in.
#[unsafe(no_mangle)]
pub fn hle_yoshi_follows(c: &mut Cpu) {
    let (mem, name) = (c.mem, c.r[3]);
    orig_fn_803b6210(c);
    let Some(yoshi) = super::played(mem) else { return };
    if let Some(ours) = as_mario::on_fluzzard(mem, name) {
        forget();
        take_up(c, yoshi, ours);
        return;
    }
    let ends_at = end_of(c, name);
    *ENDS_AT.lock().unwrap() = ends_at;
    let now = *NOW.lock().unwrap();
    let wanted = IN_PLACE_OF.iter().find(|(start, _)| starts_with(mem, name, start)).and_then(|&(_, name)| name);
    match wanted.map(|name| Motion { name, landing: None }) {
        Some(motion) if now != Some(motion) => start(c, yoshi, motion),
        None if now.is_some() => end(c, yoshi),
        _ => {}
    }
}

/// He goes over to that one, unless he is at it.
fn take_up(c: &mut Cpu, yoshi: u32, name: u32) {
    if !as_mario::is_doing(c, yoshi, name) {
        call(c, orig_fn_8040eda0, &[yoshi, name]);
    }
}

fn in_suit(mem: Mem, name: u32) -> Option<u32> {
    IN_SUIT.iter().find(|(start, _)| starts_with(mem, name, start)).map(|&(_, name)| name)
}

/// A Boo hovers, and leans into his way. Mario's animations are for another model then, and the game would have a Yoshi
/// without a rider stand and hop about.
pub fn drift(c: &mut Cpu, yoshi: u32, speed: f32, vanished: bool) {
    if HAS_VANISHED.swap(vanished, Ordering::Relaxed) != vanished && vanished {
        SHAKEN_AT.store(warp::frame(), Ordering::Relaxed);
        start(c, yoshi, VANISH);
    }
    if *NOW.lock().unwrap() == Some(VANISH) && warp::frame() < SHAKEN_AT.load(Ordering::Relaxed) + SHAKE_LASTS {
        return;
    }
    let drifted = if speed > DRIFTS { DRIFTED.fetch_add(1, Ordering::Relaxed) } else { DRIFTED.swap(0, Ordering::Relaxed) };
    let now = *NOW.lock().unwrap();
    if now != Some(DRIFT) && speed > DRIFTS && drifted >= DRIFTS_FOR {
        start(c, yoshi, DRIFT);
    } else if now != Some(HOVER) && (now != Some(DRIFT) || speed < DRIFTS / 2.0) {
        start(c, yoshi, HOVER);
    }
}

fn is_named(mem: Mem, name: u32, wanted: &[u8]) -> bool {
    let end = wanted.len() as u32;
    is_ram(name, end + 1) && mem.r8(name + end) == 0 && (0..end).all(|i| mem.r8(name + i) == wanted[i as usize])
}

fn ends_with(mem: Mem, name: u32, end: &[u8]) -> bool {
    let length = (0..LONGEST_NAME).find(|&i| !is_ram(name + i, 1) || mem.r8(name + i) == 0).unwrap_or(0);
    length >= end.len() as u32 && starts_with(mem, name + length - end.len() as u32, end)
}

#[unsafe(no_mangle)]
pub fn hle_yoshi_animates(c: &mut Cpu) {
    let (mem, name) = (c.mem, c.r[4]);
    // Nobody is seen to get on a Yoshi who is played.
    if is_played() && (travels() || starts_with(mem, name, GETS_ON)) {
        return;
    }
    // In a suit he moves as Mario does, but the game takes him for a Yoshi without a rider, who falls and lands by himself.
    // He has a suit on a frame before he is seen in it, and would shake its rider off then.
    if super::is_boo(mem) || ((super::in_suit(mem) || super::is_on_foot()) && ends_with(mem, name, ALONE)) {
        return;
    }
    if is_played() {
        fill_in(c, c.r[3]);
        if super::powers::is_fire() && is_named(mem, name, GROUND_SPIN) {
            c.r[4] = THROWS_FIRE;
            return orig_fn_8040eda0(c);
        }
        let mut now = NOW.lock().unwrap();
        if now.is_some() && is_named(mem, name, FALL) {
            return;
        }
        if let Some(ours) = as_mario::instead_of(mem, name) {
            *now = None;
            drop(now);
            let yoshi = c.r[3];
            take_up(c, yoshi, ours);
            return;
        }
        if let Some(suited) = (super::in_suit(mem) || super::powers::is_cloud()).then(|| in_suit(mem, name)).flatten() {
            match suited {
                POUND_STARTS => return moves::turn_over(),
                POUNDS => return,
                _ => {}
            }
            let motion = Some(Motion { name: suited, landing: None }).filter(|motion| IN_FLIGHT.contains(&motion.name));
            if motion.is_some() && *now == motion && !ANEW.contains(&suited) {
                return;
            }
            *now = motion;
            c.r[4] = suited;
            drop(now);
            return orig_fn_8040eda0(c);
        }
        let landing = now.take().and_then(|motion| motion.landing).filter(|_| is_named(mem, name, LANDING));
        if let Some(landing) = landing {
            c.r[4] = landing;
        } else if is_named(mem, name, THIRD_JUMP) {
            c.r[4] = TURN_OVER;
        } else if starts_with(mem, name, TUBE_SLIDE) {
            let rest = name + TUBE_SLIDE.len() as u32;
            c.r[4] = ON_TUBE.iter().find(|(start, _)| starts_with(mem, rest, start)).map_or(TUBE_SIT, |&(_, name)| name);
        }
    }
    orig_fn_8040eda0(c);
}

/// Held Z is a crouch to the game, in the air too, and each throw of ours a fall: they would end the motion at once.
#[unsafe(no_mangle)]
pub fn hle_yoshi_stops(c: &mut Cpu) {
    let now = *NOW.lock().unwrap();
    let goes_on = is_played() && now.is_some() && (travels() || is_held() || moves::is_in_air(c.mem));
    if !goes_on && !super::is_boo(c.mem) {
        orig_fn_8040ede0(c);
    }
}

/// Mario's walk weighs what Yoshi does as well: how much he stands, walks and runs. One animation alone would weigh less
/// and less, until his pose, divided by that, is no number and he is not seen.
#[unsafe(no_mangle)]
pub fn hle_yoshi_animation_weighed(c: &mut Cpu) {
    let (mem, player) = (c.mem, c.r[3]);
    let is_his = is_played() && super::yoshi_of(mem, super::state().actor).is_some_and(|yoshi| mem.r32(yoshi + PLAYER) == player);
    if is_his && ram_word(mem, player + PLAYER_GROUP).is_some_and(|group| mem.r8(group + GROUP_MIXES) == 1) {
        c.f[1].0 = 1.0;
    }
    orig_fn_8006da80(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    const YOSHIS_JOINTS: u16 = 29;

    #[test]
    fn our_animations_are_for_yoshis_joints() {
        for file in OURS.iter().map(|ours| ours.file).chain(LEANS).chain(THROWS) {
            let half = |at: usize| u16::from_be_bytes([file[at], file[at + 1]]);
            assert!(file.starts_with(b"J3D1bck1"));
            assert_eq!(half(32 + 0x0C), YOSHIS_JOINTS);
            assert!(half(32 + 0x0A) > 0);
        }
    }
}
