#include "galaxy_names.hpp"

namespace g2c {

namespace {

// From the game's own files: its English text (GalaxyName, ScenarioName) and its world maps
// (ObjectData/WorldMapNN.arc, ActorInfo/Galaxy.bcsv: the galaxies on each map; map 7 is World S).
struct Galaxy {
    const char* file;
    const char* name;
    int world;  // 0: on no world map
};
constexpr Galaxy kGalaxies[] = {
    {"AbekobeGalaxy", "Rightside Down Galaxy", 1}, {"AncientExcavationGalaxy", "Clockwork Ruins Galaxy", 6},
    {"BigGalaxy", "Supermassive Galaxy", 4}, {"BigTree2Galaxy", "Tall Trunk Galaxy", 3},
    {"BigWaterFallGalaxy", "Hightail Falls Galaxy", 2}, {"ChallengeGliderGalaxy", "Fleet Glide Galaxy", 5},
    {"ChaosGravityGalaxy", "Upside Dizzy Galaxy", 5}, {"CloudGardenGalaxy", "Cloudy Court Galaxy", 3},
    {"DigMineGalaxy", "Spin-Dig Galaxy", 1}, {"DimensionBigCastleGalaxy", "Grandmaster Galaxy", 7},
    {"FlowerHighlandGalaxy", "Honeybloom Galaxy", 2}, {"GhostConveyorGalaxy", "Haunty Halls Galaxy", 3},
    {"GoroRockGalaxy", "Boulder Bowl Galaxy", 2}, {"HomeCenterGalaxy", "Puzzle Plank Galaxy", 2},
    {"HoneyBeeVillageGalaxy", "Honeyhop Galaxy", 4}, {"IslandFleetGalaxy", "Sky Station Galaxy", 1},
    {"JungleGliderGalaxy", "Wild Glide Galaxy", 2}, {"KachikochiLavaGalaxy", "Shiverburn Galaxy", 5},
    {"KingOfKingsGalaxy", "Boss Blitz Galaxy", 7}, {"KoopaJrLv2Galaxy", "Bowser Jr.'s Fearsome Fleet", 3},
    {"LongForCastleGalaxy", "Throwback Galaxy", 6}, {"MadnessOnimasuGalaxy", "Stone Cyclone Galaxy", 7},
    {"MagicGalaxy", "Battle Belt Galaxy", 6}, {"MarioOnMarioGalaxy", "Mario Squared Galaxy", 7},
    {"MemoryRoadGalaxy", "Flash Black Galaxy", 6}, {"MokumokuValleyGalaxy", "Fluffy Bluff Galaxy", 1},
    {"MysteryCandyGalaxy", "Sweet Mystery Galaxy", 4}, {"OmoteuLandGalaxy", "Flipsville Galaxy", 4},
    {"QuicksandGalaxy", "Slipsand Galaxy", 5}, {"RedBlueExGalaxy", "Flip-Swap Galaxy", 1},
    {"SecretAthleticGalaxy", "Twisty Trials Galaxy", 7}, {"StarCreekGalaxy", "Cosmic Cove Galaxy", 2},
    {"SwitchMoveBlockGalaxy", "Flip-Out Galaxy", 7}, {"TamakoroPlanetGalaxy", "Rolling Masterpiece Galaxy", 3},
    {"TamakoroSliderGalaxy", "Rolling Coaster Galaxy", 7}, {"TeresaLabyrinthGalaxy", "Boo Moon Galaxy", 5},
    {"ThunderFleetGalaxy", "Space Storm Galaxy", 5}, {"TimerSwitchingPlatformGalaxy", "Beat Block Galaxy", 3},
    {"TropicalResortGalaxy", "Starshine Beach Galaxy", 4}, {"TwisterTowerGalaxy", "Melty Monster Galaxy", 6},
    {"UnderGroundDangeonGalaxy", "Slimy Spring Galaxy", 6}, {"VsKoopaGravityGalaxy", "Bowser's Gravity Gauntlet", 4},
    {"VsKoopaJrLv1Galaxy", "Bowser Jr.'s Fiery Flotilla", 1}, {"VsKoopaJrLv3Galaxy", "Bowser Jr.'s Boom Bunker", 5},
    {"VsKoopaLv1Galaxy", "Bowser's Lava Lair", 2}, {"VsKoopaLv3Galaxy", "Bowser's Galaxy Generator", 6},
    {"WanwanFactoryGalaxy", "Chompworks Galaxy", 4}, {"WhiteSnowGalaxy", "Freezy Flake Galaxy", 3},
    {"WorldMap01Galaxy", "World 1", 0}, {"WorldMap02Galaxy", "World 2", 0}, {"WorldMap03Galaxy", "World 3", 0},
    {"WorldMap04Galaxy", "World 4", 0}, {"WorldMap05Galaxy", "World 5", 0}, {"WorldMap06Galaxy", "World 6", 0},
    {"WorldMap07Galaxy", "World S", 0}, {"YosshiHomeGalaxy", "Yoshi Star Galaxy", 1},
};

// Each galaxy's stars by their mission number (a Green Star "Green Star N", as the game shows it)
struct Star {
    const char* galaxy;
    int scenario;
    const char* name;
};
constexpr Star kStars[] = {
    {"AbekobeGalaxy", 1, "Breaking the Laws of Gravity"}, {"AbekobeGalaxy", 2, "The Great Crate Incinerator"},
    {"AbekobeGalaxy", 3, "Green Star 1"}, {"AbekobeGalaxy", 4, "Green Star 2"},
    {"AncientExcavationGalaxy", 1, "Time for Adventure"},
    {"AncientExcavationGalaxy", 2, "The Adventure of the Purple Coins"},
    {"AncientExcavationGalaxy", 3, "The Ledge Hammer Trap"}, {"AncientExcavationGalaxy", 4, "Green Star 1"},
    {"AncientExcavationGalaxy", 5, "Green Star 2"}, {"AncientExcavationGalaxy", 6, "Green Star 3"},
    {"BigGalaxy", 1, "Huge Trouble with Big Wigglers"}, {"BigGalaxy", 2, "Big Wigglers Speed Run"},
    {"BigGalaxy", 3, "In Full Bloom"}, {"BigGalaxy", 4, "Green Star 1"}, {"BigGalaxy", 5, "Green Star 2"},
    {"BigGalaxy", 6, "Green Star 3"}, {"BigTree2Galaxy", 1, "The Flotacious Blimp Fruit"},
    {"BigTree2Galaxy", 2, "Tall Trunk's Big Slide"}, {"BigTree2Galaxy", 3, "Tall Trunk's Purple Coin Slide"},
    {"BigTree2Galaxy", 4, "Green Star 1"}, {"BigTree2Galaxy", 5, "Green Star 2"}, {"BigTree2Galaxy", 6, "Green Star 3"},
    {"BigWaterFallGalaxy", 1, "Hot-Stepping Dash Pepper"}, {"BigWaterFallGalaxy", 2, "Hightail Falls Speed Run"},
    {"BigWaterFallGalaxy", 3, "Silver Stars in Hightail Falls"}, {"BigWaterFallGalaxy", 4, "Green Star 1"},
    {"BigWaterFallGalaxy", 5, "Green Star 2"}, {"BigWaterFallGalaxy", 6, "Green Star 3"},
    {"ChallengeGliderGalaxy", 1, "Fluzzard's Wild Battlefield Glide"},
    {"ChallengeGliderGalaxy", 2, "Fastest Feathers in the Galaxy"}, {"ChallengeGliderGalaxy", 3, "Green Star 1"},
    {"ChallengeGliderGalaxy", 4, "Green Star 2"}, {"ChaosGravityGalaxy", 1, "A Walk on the Weird Side"},
    {"ChaosGravityGalaxy", 2, "Burning Upside Dizzy"}, {"ChaosGravityGalaxy", 3, "Green Star 1"},
    {"ChaosGravityGalaxy", 4, "Green Star 2"}, {"CloudGardenGalaxy", 1, "Head in the Clouds"},
    {"CloudGardenGalaxy", 2, "The Shadow Lining"}, {"CloudGardenGalaxy", 3, "Silver Stars in the Purple Pond"},
    {"CloudGardenGalaxy", 4, "Green Star 1"}, {"CloudGardenGalaxy", 5, "Green Star 2"},
    {"CloudGardenGalaxy", 6, "Green Star 3"}, {"DigMineGalaxy", 1, "Digga-Leg's Planet"},
    {"DigMineGalaxy", 3, "Digga-Leg's Daredevil Run"}, {"DigMineGalaxy", 2, "Silver Stars Down Deep"},
    {"DigMineGalaxy", 4, "Green Star 1"}, {"DigMineGalaxy", 5, "Green Star 2"}, {"DigMineGalaxy", 6, "Green Star 3"},
    {"DimensionBigCastleGalaxy", 1, "The Ultimate Test"}, {"DimensionBigCastleGalaxy", 2, "The Perfect Run"},
    {"FlowerHighlandGalaxy", 1, "Bumble Beginnings"}, {"FlowerHighlandGalaxy", 2, "The Secret Wall Jump"},
    {"FlowerHighlandGalaxy", 3, "Green Star 1"}, {"FlowerHighlandGalaxy", 4, "Green Star 2"},
    {"GhostConveyorGalaxy", 2, "Sneaking Down the Creepy Corridor"},
    {"GhostConveyorGalaxy", 3, "Spooky Cosmic Clone Chase"}, {"GhostConveyorGalaxy", 1, "A Glimmer of Bulb Berry"},
    {"GhostConveyorGalaxy", 4, "Green Star 1"}, {"GhostConveyorGalaxy", 5, "Green Star 2"},
    {"GhostConveyorGalaxy", 6, "Green Star 3"}, {"GoroRockGalaxy", 1, "Rock and Rollodillo"},
    {"GoroRockGalaxy", 2, "Rolling Crabber Romp"}, {"GoroRockGalaxy", 3, "C'mere, Goomba"},
    {"GoroRockGalaxy", 4, "Green Star 1"}, {"GoroRockGalaxy", 5, "Green Star 2"}, {"GoroRockGalaxy", 6, "Green Star 3"},
    {"HomeCenterGalaxy", 1, "The Puzzling Picture Block"}, {"HomeCenterGalaxy", 3, "Bugaboom's Back"},
    {"HomeCenterGalaxy", 2, "Purple Coin Shadow Vault"}, {"HomeCenterGalaxy", 4, "Green Star 1"},
    {"HomeCenterGalaxy", 5, "Green Star 2"}, {"HomeCenterGalaxy", 6, "Green Star 3"},
    {"HoneyBeeVillageGalaxy", 1, "The Sweetest Silver Stars"}, {"HoneyBeeVillageGalaxy", 2, "The Chimp's Score Challenge"},
    {"HoneyBeeVillageGalaxy", 3, "Green Star 1"}, {"HoneyBeeVillageGalaxy", 4, "Green Star 2"},
    {"IslandFleetGalaxy", 1, "Peewee Piranha's Temper Tantrum"}, {"IslandFleetGalaxy", 2, "Storming the Sky Fleet"},
    {"IslandFleetGalaxy", 3, "Peewee Piranha's Speed Run"}, {"IslandFleetGalaxy", 4, "Green Star 1"},
    {"IslandFleetGalaxy", 5, "Green Star 2"}, {"IslandFleetGalaxy", 6, "Green Star 3"},
    {"JungleGliderGalaxy", 1, "Fluzzard's First Flight"}, {"JungleGliderGalaxy", 2, "Jungle Fluzzard Race"},
    {"JungleGliderGalaxy", 3, "Green Star 1"}, {"JungleGliderGalaxy", 4, "Green Star 2"},
    {"KachikochiLavaGalaxy", 1, "Prince Pikante's Peppery Mood"},
    {"KachikochiLavaGalaxy", 3, "The Chimp's Ultimate Skating Challenge"},
    {"KachikochiLavaGalaxy", 2, "Octo-Army Icy Rainbow Romp"}, {"KachikochiLavaGalaxy", 4, "Green Star 1"},
    {"KachikochiLavaGalaxy", 5, "Green Star 2"}, {"KachikochiLavaGalaxy", 6, "Green Star 3"},
    {"KingOfKingsGalaxy", 1, "Throwback Throwdown"}, {"KingOfKingsGalaxy", 2, "Throwback Throwdown Speed Run"},
    {"KingOfKingsGalaxy", 3, "Green Star 1"}, {"KingOfKingsGalaxy", 4, "Green Star 2"},
    {"KoopaJrLv2Galaxy", 1, "Bowser Jr.'s Mighty Megahammer"}, {"KoopaJrLv2Galaxy", 2, "Megahammer's Daredevil Bash"},
    {"KoopaJrLv2Galaxy", 3, "Green Star 1"}, {"KoopaJrLv2Galaxy", 4, "Green Star 2"},
    {"LongForCastleGalaxy", 1, "Return of the Whomp King"}, {"LongForCastleGalaxy", 3, "Whomp Silver Star Speed Run"},
    {"LongForCastleGalaxy", 2, "Silver Stars in the Whomp Fortress"}, {"LongForCastleGalaxy", 4, "Green Star 1"},
    {"LongForCastleGalaxy", 5, "Green Star 2"}, {"LongForCastleGalaxy", 6, "Green Star 3"},
    {"MadnessOnimasuGalaxy", 1, "Silver Stars on the Cyclone"}, {"MadnessOnimasuGalaxy", 2, "Tox Box Speed Run"},
    {"MadnessOnimasuGalaxy", 3, "Green Star 1"}, {"MadnessOnimasuGalaxy", 4, "Green Star 2"},
    {"MagicGalaxy", 1, "Mini-Planet Mega-Run"}, {"MagicGalaxy", 2, "Mini-Planet Daredevil Run"},
    {"MagicGalaxy", 3, "Snacktime for Gobblegut"}, {"MagicGalaxy", 4, "Green Star 1"}, {"MagicGalaxy", 5, "Green Star 2"},
    {"MagicGalaxy", 6, "Green Star 3"}, {"MarioOnMarioGalaxy", 1, "Make Mario a Star"},
    {"MarioOnMarioGalaxy", 2, "Luigi's Purple Coin Chaos"}, {"MarioOnMarioGalaxy", 3, "Green Star 1"},
    {"MarioOnMarioGalaxy", 4, "Green Star 2"}, {"MemoryRoadGalaxy", 1, "Jumping Around in the Dark"},
    {"MemoryRoadGalaxy", 2, "Dark Octo-Army Romp"}, {"MemoryRoadGalaxy", 3, "Green Star 1"},
    {"MemoryRoadGalaxy", 4, "Green Star 2"}, {"MokumokuValleyGalaxy", 1, "Search for the Toad Brigade Captain"},
    {"MokumokuValleyGalaxy", 3, "Every Planet Has Its Price"}, {"MokumokuValleyGalaxy", 2, "The Chimp's Stomp Challenge"},
    {"MokumokuValleyGalaxy", 4, "Green Star 1"}, {"MokumokuValleyGalaxy", 5, "Green Star 2"},
    {"MokumokuValleyGalaxy", 6, "Green Star 3"}, {"MysteryCandyGalaxy", 1, "Bulb Berry's Mysterious Glow"},
    {"MysteryCandyGalaxy", 2, "Bulb Berry's Purple Coin Glow"}, {"MysteryCandyGalaxy", 3, "Green Star 1"},
    {"MysteryCandyGalaxy", 4, "Green Star 2"}, {"OmoteuLandGalaxy", 1, "Flip-Flopping in Flipsville"},
    {"OmoteuLandGalaxy", 3, "Purple Coin Spin Speed Run"}, {"OmoteuLandGalaxy", 2, "Flipsville's New Digs"},
    {"OmoteuLandGalaxy", 4, "Green Star 1"}, {"OmoteuLandGalaxy", 5, "Green Star 2"},
    {"OmoteuLandGalaxy", 6, "Green Star 3"}, {"QuicksandGalaxy", 1, "Squizzard's Sandy Sinkhole"},
    {"QuicksandGalaxy", 2, "Sailing the Sandy Seas"}, {"QuicksandGalaxy", 3, "Squizzard's Daredevil Run"},
    {"QuicksandGalaxy", 4, "Green Star 1"}, {"QuicksandGalaxy", 5, "Green Star 2"}, {"QuicksandGalaxy", 6, "Green Star 3"},
    {"RedBlueExGalaxy", 1, "Think Before You Shake"}, {"RedBlueExGalaxy", 2, "Purple Coin Flip 'n' Sprint"},
    {"RedBlueExGalaxy", 3, "Green Star 1"}, {"RedBlueExGalaxy", 4, "Green Star 2"},
    {"SecretAthleticGalaxy", 1, "Spinning and Spinning and Spinning"},
    {"SecretAthleticGalaxy", 2, "Turning Turning Double Time"}, {"SecretAthleticGalaxy", 3, "Green Star 1"},
    {"SecretAthleticGalaxy", 4, "Green Star 2"}, {"StarCreekGalaxy", 1, "Twin Falls Hideaway"},
    {"StarCreekGalaxy", 3, "Catch That Star Bunny"}, {"StarCreekGalaxy", 2, "Exploring the Cosmic Cavern"},
    {"StarCreekGalaxy", 4, "Green Star 1"}, {"StarCreekGalaxy", 5, "Green Star 2"}, {"StarCreekGalaxy", 6, "Green Star 3"},
    {"SwitchMoveBlockGalaxy", 1, "Wicked Wall Jumps"}, {"SwitchMoveBlockGalaxy", 2, "Cosmic Clone Wall Jumpers"},
    {"SwitchMoveBlockGalaxy", 3, "Green Star 1"}, {"SwitchMoveBlockGalaxy", 4, "Green Star 2"},
    {"TamakoroPlanetGalaxy", 1, "Silver Chomp Grudge Match"}, {"TamakoroPlanetGalaxy", 2, "Masterpiece Speed Run"},
    {"TamakoroPlanetGalaxy", 3, "Green Star 1"}, {"TamakoroPlanetGalaxy", 4, "Green Star 2"},
    {"TamakoroSliderGalaxy", 1, "The Rainbow Road Roll"}, {"TamakoroSliderGalaxy", 2, "Purple Coins on the Rainbow Road"},
    {"TamakoroSliderGalaxy", 3, "Green Star 1"}, {"TamakoroSliderGalaxy", 4, "Green Star 2"},
    {"TeresaLabyrinthGalaxy", 1, "Silver Stars Pop-Up"}, {"TeresaLabyrinthGalaxy", 2, "Haunting the Howling Tower"},
    {"TeresaLabyrinthGalaxy", 3, "The Star in the Sinking Swamp"}, {"TeresaLabyrinthGalaxy", 4, "Green Star 1"},
    {"TeresaLabyrinthGalaxy", 5, "Green Star 2"}, {"TeresaLabyrinthGalaxy", 6, "Green Star 3"},
    {"ThunderFleetGalaxy", 1, "Follow Me, Bob-omb"}, {"ThunderFleetGalaxy", 2, "To the Top of Topman's Tower"},
    {"ThunderFleetGalaxy", 3, "C'mere, Topman"}, {"ThunderFleetGalaxy", 4, "Green Star 1"},
    {"ThunderFleetGalaxy", 5, "Green Star 2"}, {"ThunderFleetGalaxy", 6, "Green Star 3"},
    {"TimerSwitchingPlatformGalaxy", 1, "Step to the Beep"},
    {"TimerSwitchingPlatformGalaxy", 2, "Silver Stars in Double Time"}, {"TimerSwitchingPlatformGalaxy", 3, "Green Star 1"},
    {"TimerSwitchingPlatformGalaxy", 4, "Green Star 2"}, {"TropicalResortGalaxy", 2, "Climbing the Cloudy Tower"},
    {"TropicalResortGalaxy", 1, "Surf, Sand, and Silver Stars"}, {"TropicalResortGalaxy", 3, "Purple Coin Beach Dash"},
    {"TropicalResortGalaxy", 4, "Green Star 1"}, {"TropicalResortGalaxy", 5, "Green Star 2"},
    {"TropicalResortGalaxy", 6, "Green Star 3"}, {"TwisterTowerGalaxy", 1, "The Magnificent Magma Sea"},
    {"TwisterTowerGalaxy", 2, "A Stroll Down Rolling Lane"}, {"TwisterTowerGalaxy", 3, "The Chimp's Bowling Challenge"},
    {"TwisterTowerGalaxy", 4, "Green Star 1"}, {"TwisterTowerGalaxy", 5, "Green Star 2"},
    {"TwisterTowerGalaxy", 6, "Green Star 3"}, {"UnderGroundDangeonGalaxy", 1, "The Deep Shell Well"},
    {"UnderGroundDangeonGalaxy", 2, "The Chimp's Coin Challenge"}, {"UnderGroundDangeonGalaxy", 3, "Green Star 1"},
    {"UnderGroundDangeonGalaxy", 4, "Green Star 2"}, {"VsKoopaGravityGalaxy", 1, "Breaking into Bowser's Castle"},
    {"VsKoopaGravityGalaxy", 2, "Gravity Star Speed Run"}, {"VsKoopaGravityGalaxy", 3, "Green Star 1"},
    {"VsKoopaGravityGalaxy", 4, "Green Star 2"}, {"VsKoopaJrLv1Galaxy", 1, "Gobblegut's Aching Belly"},
    {"VsKoopaJrLv1Galaxy", 2, "Fiery Flotilla Speed Run"}, {"VsKoopaJrLv1Galaxy", 3, "Green Star 1"},
    {"VsKoopaJrLv1Galaxy", 4, "Green Star 2"}, {"VsKoopaJrLv3Galaxy", 1, "Bowser Jr.'s Boomsday Machine"},
    {"VsKoopaJrLv3Galaxy", 2, "Boomsday Machine Daredevil Run"}, {"VsKoopaJrLv3Galaxy", 3, "Green Star 1"},
    {"VsKoopaJrLv3Galaxy", 4, "Green Star 2"}, {"VsKoopaLv1Galaxy", 1, "Bowser's Big Lava Power Party"},
    {"VsKoopaLv1Galaxy", 2, "Lava Lair Speed Run"}, {"VsKoopaLv1Galaxy", 3, "Green Star 1"},
    {"VsKoopaLv1Galaxy", 4, "Green Star 2"}, {"VsKoopaLv3Galaxy", 1, "Bowser's Fortified Fortress"},
    {"VsKoopaLv3Galaxy", 2, "Bowser's Big Bad Speed Run"}, {"VsKoopaLv3Galaxy", 3, "Green Star 1"},
    {"VsKoopaLv3Galaxy", 4, "Green Star 2"}, {"WanwanFactoryGalaxy", 1, "Where the Chomps Are Made of Gold"},
    {"WanwanFactoryGalaxy", 3, "Cosmic Clones in the Chompworks"}, {"WanwanFactoryGalaxy", 2, "Spring into the Chompworks"},
    {"WanwanFactoryGalaxy", 4, "Green Star 1"}, {"WanwanFactoryGalaxy", 5, "Green Star 2"},
    {"WanwanFactoryGalaxy", 6, "Green Star 3"}, {"WhiteSnowGalaxy", 1, "Bowser on Ice"},
    {"WhiteSnowGalaxy", 2, "Sorbetti's Chilly Reception"}, {"WhiteSnowGalaxy", 3, "The Chimp's Skating Challenge"},
    {"WhiteSnowGalaxy", 4, "Green Star 1"}, {"WhiteSnowGalaxy", 5, "Green Star 2"}, {"WhiteSnowGalaxy", 6, "Green Star 3"},
    {"YosshiHomeGalaxy", 1, "Saddle Up with Yoshi"}, {"YosshiHomeGalaxy", 2, "Spiny Control"},
    {"YosshiHomeGalaxy", 3, "Spiny Rainbow Romp"}, {"YosshiHomeGalaxy", 4, "Green Star 1"},
    {"YosshiHomeGalaxy", 5, "Green Star 2"}, {"YosshiHomeGalaxy", 6, "Green Star 3"},
};

const Galaxy* find(const std::string& file) {
    for (const Galaxy& g : kGalaxies)
        if (file == g.file) return &g;
    return nullptr;
}

}  // namespace

const char* galaxyName(const std::string& file) {
    const Galaxy* g = find(file);
    return g ? g->name : nullptr;
}

const char* galaxyWorld(const std::string& file) {
    static const char* const kWorlds[] = {nullptr, "World 1", "World 2", "World 3", "World 4", "World 5", "World 6", "World S"};
    const Galaxy* g = find(file);
    return g ? kWorlds[g->world] : nullptr;
}

const char* starName(const std::string& file, int scenario) {
    for (const Star& s : kStars)
        if (s.scenario == scenario && file == s.galaxy) return s.name;
    return nullptr;
}

}  // namespace g2c
