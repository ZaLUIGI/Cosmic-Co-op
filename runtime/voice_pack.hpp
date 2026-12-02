#pragma once

// Voice packs for the playable characters (characters.hpp): the player's own voice clips, played
// in place of Mario's and Luigi's when that character is played. Laid out as
//   mods/voices/<character>/<action>/*.wav
// with <character> the settings.ini name (wario, waluigi, toad, peach, rosalina, chimp, princess_luigi,
// mario, luigi) and <action> one of the folders below. Each time Mario says something of an action,
// one clip of that folder (picked at random, never the same twice in a row) plays instead, and his
// own voice is silenced. An action with no clips takes the clips of the next action in its
// kVoiceActionFallback list that has some (a back flip uses jump3, then triplejump, then jump2...).
// A character with a voice pack never says anything in Mario's voice: a voice of an action none of
// whose fallbacks has clips is silent. Only a character with no clips at all keeps his voice (at the
// character's pitch). WAV files: PCM, 8/16/24-bit or float, mono or stereo, any rate.

#include "memory.hpp"

#include <filesystem>
#include <map>
#include <mutex>
#include <random>
#include <string>
#include <vector>

namespace g2c {

enum class VoiceAction : int {
    Jump,        // a single jump, a jump from standing
    Jump2,       // the second jump of a series, a springy or object jump, Yoshi dismount
    Jump3,       // high dive
    Spin,        // spin, spin cancel, a roll in water
    GroundPound, // ground pound
    Land,        // landings that get a voice
    Damage,      // every kind of hurt that isn't fire or electric
    Death,       // the last hit, collapsing, drowning, sinking
    Effort,      // straining: ledge grabs, lifting, pushing, crouching, digging
    Sleep,       // yawning and snoring
    Select,      // picked from the Character list
    // finer actions
    WallJump,        // wall jump
    TripleJump,      // the third jump of a series
    Backflip,        // back flip
    LongJump,        // long jump
    Attack,          // punch, kick, stomp, throw, spin drop, tornado, Rock roll, Drill start
    GroundPoundLand, // ground pound landing
    Entrance,        // landing at a stage's start, going into a galaxy
    Burn,            // fire, burning, running on spikes
    Shock,           // electricity, numbness
    Fall,            // falling out of the stage
    Yawn,            // yawn, lying idle
    Snore,           // snores
    StarGet,         // a Power Star or Grand Star got, the star-get pose
    Launch,          // Launch Star, Sling Star, Fluzzard flight, shot out of a pipe
    Surprise,        // panic, a narrow jump, cutscene surprises
    Relief,          // getting up from a burn, shock or freeze, tired, sighs and nods in cutscenes
    Count
};

inline constexpr const char* kVoiceActionFolders[] = {"jump", "jump2", "jump3", "spin", "groundpound", "land", "damage", "death", "effort", "sleep", "select",
                                                      "walljump", "triplejump", "backflip", "longjump", "attack", "groundpound_land", "entrance", "burn", "shock",
                                                      "fall", "yawn", "snore", "starget", "launch", "surprise", "relief"};
// What an action without clips plays instead: the first of these with clips (Count ends a list).
inline constexpr int kVoiceFallbacks = 4;
inline constexpr VoiceAction kVoiceActionFallback[][kVoiceFallbacks] = {
#define VA(x) VoiceAction::x
#define END VoiceAction::Count
    {END, END, END, END},                                   // jump
    {VA(Jump), END, END, END},                              // jump2
    {VA(TripleJump), VA(Jump2), VA(Jump), END},             // jump3
    {VA(Attack), VA(Jump2), VA(Jump), END},                 // spin
    {VA(Attack), VA(Spin), VA(Jump), END},                  // groundpound
    {VA(Effort), VA(Jump), END, END},                       // land
    {VA(Burn), VA(Shock), END, END},                        // damage
    {VA(Fall), VA(Damage), END, END},                       // death
    {VA(Jump), END, END, END},                              // effort
    {VA(Yawn), END, END, END},                              // sleep
    {VA(Entrance), VA(StarGet), END, END},                  // select
    {VA(Jump2), VA(Jump), END, END},                        // walljump
    {VA(Jump3), VA(StarGet), VA(Jump2), VA(Jump)},          // triplejump
    {VA(Jump3), VA(TripleJump), VA(Jump2), VA(Jump)},       // backflip
    {VA(Jump3), VA(TripleJump), VA(Jump2), VA(Jump)},       // longjump
    {VA(Spin), VA(Jump2), VA(Jump), END},                   // attack
    {VA(GroundPound), VA(Land), VA(Effort), END},           // groundpound_land
    {VA(Land), VA(Select), VA(StarGet), END},               // entrance
    {VA(Damage), VA(Shock), END, END},                      // burn
    {VA(Damage), VA(Burn), END, END},                       // shock
    {VA(Death), VA(Damage), END, END},                      // fall
    {VA(Sleep), END, END, END},                             // yawn
    {VA(Sleep), END, END, END},                             // snore
    {VA(TripleJump), VA(Jump3), VA(Jump2), END},            // starget
    {VA(TripleJump), VA(Jump3), VA(LongJump), VA(Jump2)},   // launch
    {VA(Effort), VA(Jump2), END, END},                      // surprise
    {VA(Effort), VA(Land), END, END},                       // relief
#undef VA
#undef END
};
static_assert(sizeof(kVoiceActionFolders) / sizeof(kVoiceActionFolders[0]) == static_cast<int>(VoiceAction::Count));
static_assert(sizeof(kVoiceActionFallback) / sizeof(kVoiceActionFallback[0]) == static_cast<int>(VoiceAction::Count));

// The action of one of Mario's voice clips (sound ID 0x0001xxxx), or Count for one not covered.
VoiceAction voiceActionOf(u32 soundId);

class VoicePack {
public:
    // Loads every character's clips: `dirs[i]` is character i's folder (mods/voices/<character>, or
    // a mod's), holding one folder per action; empty for none.
    void load(const std::vector<std::filesystem::path>& dirs);
    bool has(int character, VoiceAction a) const;
    // Whether the character has any clips: then Mario's voice is never heard for it.
    bool owns(int character) const;
    // The action whose clips play for `a`: itself, or its first fallback with clips (Count: none).
    VoiceAction resolve(int character, VoiceAction a) const;
    // Starts a clip of that action (a random one) for a speaker (0: this player; another player's
    // puppet: its own key), cutting off that speaker's clip still playing, at `gain`. Guest thread.
    void play(int character, VoiceAction a, u32 speaker = 0, float gain = 1.0f);
    // A speaker's clip's loudness while it plays (a puppet's sound as near or far as the game has it).
    void setGain(u32 speaker, float gain);
    // Adds the playing clips into 32 kHz stereo samples, at `gain`. Audio output (guest thread).
    void mix(s16* stereo, std::size_t frames, float gain);
    int clipCount() const { return mCount; }
    // One of the game's own wave samples (a teammate's Mario or Luigi voice: the wave set this player
    // never loads), by its key, decoded the first time from the disc's .aw bytes (format 0: 4-bit
    // AFC, 1: 2-bit AFC, 2: PCM8, 3: PCM16; `coefs`: AFC's 16 filter pairs) at its sample rate, then
    // played like a clip for that speaker. False if it couldn't be decoded.
    bool playWave(u64 key, const std::vector<u8>* bytes, int format, float rate, const s16* coefs, u32 speaker, float gain);
    bool hasWave(u64 key) const;

private:
    using Clip = std::vector<float>;  // 32 kHz mono
    std::vector<std::vector<std::vector<Clip>>> mClips;  // [character][action][clip]
    std::vector<int> mOwned;                              // clips per character
    std::map<u64, Clip> mWaves;                           // the game's waves decoded (playWave)
    mutable std::mutex mLock;
    struct Voice {
        u32 speaker;
        const Clip* clip;
        std::size_t pos;
        float gain;
    };
    std::vector<Voice> mVoices;  // playing, one per speaker
    int mLast[2] = {-1, -1};  // the last clip played, not repeated straight away
    std::mt19937 mRng{12345};
    int mCount = 0;
};

}  // namespace g2c
