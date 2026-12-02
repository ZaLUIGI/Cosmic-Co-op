#include "voice_pack.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <fstream>

namespace g2c {

namespace fs = std::filesystem;

VoiceAction voiceActionOf(u32 id) {
    // Every voice of the player's category (sound IDs 0x0001xxxx), by its name in the sound table
    // (AudioRes/SMR.szs, the bstn section's PLAYER_VOICE list: SE_PV_*, its index the ID's low half),
    // with Mario's voice table (lbl_806C20C0, Japanese names) and ActionSound.bcsv (which actors and
    // animations play them).
    switch (id) {
    case 0x10000: case 0x10057: return VoiceAction::Jump;                       // JUMP_S, JUMP_STAND_AUTO
    case 0x10001: case 0x10005: case 0x1005A: case 0x10063: case 0x10067:
        return VoiceAction::Jump2;  // JUMP_M, JUMP_JOY (objects, springs, launch flowers), JUMP_FROM_YOSHI, DRILL_MR_END, ROLL_IN_WATER_RECOVER
    case 0x10013: return VoiceAction::WallJump;                                 // GUARD (the wall bounce)
    case 0x10002: return VoiceAction::TripleJump;                               // JUMP_L
    case 0x10003: return VoiceAction::Backflip;                                 // JUMP_TURN
    case 0x10004: return VoiceAction::LongJump;                                 // JUMP_LONG
    case 0x1004F: return VoiceAction::Jump3;                                    // HIGH_DIVE
    case 0x10033: case 0x10035: case 0x10066: return VoiceAction::Spin;         // SPIN, SPIN_CANCEL, ROLL_IN_WATER
    case 0x1000A: case 0x1000B: case 0x1000C: case 0x10010: case 0x10016: case 0x10034: case 0x1005B: case 0x1005C: case 0x10061:
        return VoiceAction::Attack;  // PUNCH (and the spin drop), KICK, TWIST_START, THROW, STRONG_ATTACK, STOMP, ROCK_MR_ROLL_START / _DASH, DRILL_MR_START
    case 0x10007: return VoiceAction::GroundPound;                              // HIP_DROP
    case 0x10032: return VoiceAction::GroundPoundLand;                          // HIP_DROP_LAND
    case 0x10006: case 0x10065: return VoiceAction::Land;                       // LAND, PETIT_PORTER_END
    case 0x10031: case 0x10080: case 0x10081: case 0x10082:
        return VoiceAction::Entrance;  // LAND_COOL (a stage's start), INTO_GALAXY, INTO_BOSS_GALAXY, MSHIP_INTO_WMAP
    case 0x10017: case 0x1001A: case 0x10028: return VoiceAction::Burn;         // BURN, BURN_RUN, NEEDLE_DAMAGE_RUN
    case 0x10019: case 0x1005F: return VoiceAction::Shock;                      // ELEC_DAMAGE, NUMB
    case 0x10008: case 0x10009: case 0x10026: case 0x10027: case 0x1003B: case 0x1003E: case 0x1004D: case 0x10052: case 0x1006F: case 0x1007C:
        return VoiceAction::Damage;  // DAMAGE_S / _L, THROWN, NEEDLE_DAMAGE, DAMAGE_S_WATER, FREEZE, DIE_ROCK_CRASH (crushed),
                                     // COLD_WATER_DAMAGE, the cutscenes' hits (D_KP_MR_BLOWED_OFF, D_ED_MR_HITTED_BY_RUBA)
    case 0x10018: return VoiceAction::Fall;                                     // FALL_DIE
    case 0x1000D: case 0x1000E: case 0x1003A: case 0x1003C: case 0x1003D: case 0x10051:
        return VoiceAction::Death;  // LAST_DAMAGE, DOWN, FAINTED, LAST_DAMAGE_WATER, DOWN_WATER, MUD_SINK
    case 0x1000F: case 0x10011: case 0x10012: case 0x10015: case 0x10041: case 0x10042: case 0x10043: case 0x10044: case 0x10045:
    case 0x10046: case 0x1004E: case 0x10050: case 0x10053: case 0x1005D: case 0x10062: case 0x1006C: case 0x1007A:
        return VoiceAction::Effort;  // LIFT_UP, STRAIN, CATCH, PREPARE_ATTACK, CLIFF_FALL_HANG, CLIFF_CLIMB, BURY_HEAD (_RECOVER),
                                     // BURY_FOOT (_RECOVER), SQUAT, DIE_MUD (sinking in sand), WALL_HIT_BODY, ROCK_MR_ROLL_ACCEL,
                                     // DRILL_MR_DIG_START, glaring at the Koopa King, standing in the wind (the ending)
    case 0x1001F: case 0x10038: return VoiceAction::Yawn;                       // YAWN, LIE_WAIT
    case 0x10020: case 0x10021: return VoiceAction::Snore;                      // SLEEP_1, SLEEP_2
    case 0x1002E: case 0x1002F: case 0x10030: case 0x10047: case 0x10048: case 0x10049: case 0x1004A: case 0x1004B: case 0x10056: case 0x1007F:
        return VoiceAction::StarGet;  // the star-get sequence (DM_ASTRO_RET_AIR_TURN / _LANDING / _RELIEVED: flying off with the
                                      // star, catching it, the wave), REACHED_POWER_STAR, TOUCH_GRAND_STAR_1 / _2, POWER_STAR_GET,
                                      // GRAND_STAR_GET, LUIGI_STAR_GET_WITH, the ending's cheer (D_ED_MR_YAHOO_AT_LAST)
    case 0x10014: case 0x1001C: case 0x10058: case 0x10060: case 0x10064: case 0x10068: case 0x10069:
        return VoiceAction::Launch;  // SHOOT_UP, WII, JUMP_FSHIP_DOKAN (shot out of a pipe or chimney), S_SPIN_DRIVER (Launch and
                                     // Sling Stars), PETIT_PORTER_BEGIN, GLIBIRD_FLY, LV_GLIBIRD_HIGH_SPEED (Fluzzard)
    case 0x10023: case 0x10024: case 0x10025: case 0x10029: case 0x1002A: case 0x1002B: case 0x1002C: case 0x1002D: case 0x10054:
    case 0x10059: case 0x1006A: case 0x1006D: case 0x10070: case 0x10071: case 0x10074: case 0x10076: case 0x10078: case 0x10083:
        return VoiceAction::Surprise;  // DEMO_NOTICE, DEMO_WAKEUP_FAST, UPSET (panic, a fountain's jump), DM_MEET_TICO_*,
                                       // LIBRARY_SURPRISE, JUMP_BARELY (a missed jump), the cutscenes' surprises (the Koopa
                                       // King's castle and battles, the ending), BECOME_PUPPET
    case 0x1001B: case 0x10022: case 0x10036: case 0x10037: case 0x10039: case 0x1003F: case 0x10040: case 0x1004C: case 0x1005E:
    case 0x1006B: case 0x1006E: case 0x10072: case 0x10075: case 0x10077: case 0x10079: case 0x1007B: case 0x1007D: case 0x1007E:
        return VoiceAction::Relief;  // BURN_RECOVER, RELEAVED, NEEDLE_DAMAGE_RECOVER, SIT_DOWN_WAIT, ELEC_DAMAGE_RECOVER,
                                     // FREEZE_RECOVER (_AFTER), TIRED, ROCK_MR_END, the cutscenes' nods, sighs and smiles
    // Not the player's: 0x10073 (Peach calling for Mario or Luigi in the last battle) and the
    // dummies (0x1001D, 0x1001E, 0x10055) keep the game's sound.
    default: return VoiceAction::Count;
    }
}

namespace {

// A WAV file as 32 kHz mono floats; empty if it isn't a PCM / float WAV.
std::vector<float> readWav(const fs::path& p) {
    std::ifstream f(p, std::ios::binary);
    std::vector<u8> d((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
    auto u16le = [&](std::size_t o) { return static_cast<u32>(d[o] | (d[o + 1] << 8)); };
    auto u32le = [&](std::size_t o) { return static_cast<u32>(d[o] | (d[o + 1] << 8) | (d[o + 2] << 16) | (static_cast<u32>(d[o + 3]) << 24)); };
    if (d.size() < 44 || std::memcmp(d.data(), "RIFF", 4) || std::memcmp(d.data() + 8, "WAVE", 4)) return {};
    u32 format = 0, channels = 0, rate = 0, bits = 0;
    std::size_t data = 0, dataSize = 0;
    for (std::size_t o = 12; o + 8 <= d.size();) {
        const u32 size = u32le(o + 4);
        if (!std::memcmp(d.data() + o, "fmt ", 4) && o + 24 <= d.size()) {
            format = u16le(o + 8), channels = u16le(o + 10), rate = u32le(o + 12), bits = u16le(o + 22);
            if (format == 0xFFFE && size >= 40) format = u16le(o + 32);  // WAVE_FORMAT_EXTENSIBLE: the sub-format
        } else if (!std::memcmp(d.data() + o, "data", 4)) {
            data = o + 8, dataSize = std::min<std::size_t>(size, d.size() - data);
        }
        o += 8 + size + (size & 1);
    }
    const u32 bytes = bits / 8;
    if (!data || !channels || !rate || !bytes || (format != 1 && format != 3)) return {};
    const std::size_t frames = dataSize / (bytes * channels);
    std::vector<float> mono(frames);
    for (std::size_t i = 0; i < frames; i++) {
        float sum = 0;
        for (u32 ch = 0; ch < channels; ch++) {
            const u8* s = &d[data + (i * channels + ch) * bytes];
            float v = 0;
            if (format == 3 && bits == 32) std::memcpy(&v, s, 4);
            else if (bits == 8) v = (s[0] - 128) / 128.0f;
            else if (bits == 16) v = static_cast<s16>(s[0] | (s[1] << 8)) / 32768.0f;
            else if (bits == 24) v = static_cast<float>((static_cast<s32>((s[0] << 8) | (s[1] << 16) | (s[2] << 24))) >> 8) / 8388608.0f;
            else if (bits == 32) v = static_cast<float>(static_cast<s32>(s[0] | (s[1] << 8) | (s[2] << 16) | (static_cast<u32>(s[3]) << 24))) / 2147483648.0f;
            sum += v;
        }
        mono[i] = sum / static_cast<float>(channels);
    }
    if (rate == 32000) return mono;
    // Linear resampling to 32 kHz.
    const double step = static_cast<double>(rate) / 32000.0;
    std::vector<float> out(static_cast<std::size_t>(frames / step));
    for (std::size_t i = 0; i < out.size(); i++) {
        const double at = i * step;
        const std::size_t k = static_cast<std::size_t>(at);
        const float t = static_cast<float>(at - k);
        out[i] = mono[k] + (k + 1 < frames ? (mono[k + 1] - mono[k]) * t : 0.0f);
    }
    return out;
}

}  // namespace

void VoicePack::load(const std::vector<fs::path>& dirs) {
    std::lock_guard<std::mutex> g(mLock);
    mClips.assign(dirs.size(), std::vector<std::vector<Clip>>(static_cast<int>(VoiceAction::Count)));
    mOwned.assign(dirs.size(), 0);
    mCount = 0;
    mVoices.clear();
    std::error_code ec;
    for (std::size_t c = 0; c < dirs.size(); c++) {
        if (dirs[c].empty()) continue;
        for (int a = 0; a < static_cast<int>(VoiceAction::Count); a++) {
            const fs::path dir = dirs[c] / kVoiceActionFolders[a];
            if (!fs::is_directory(dir, ec)) continue;
            std::vector<fs::path> files;
            for (const auto& e : fs::directory_iterator(dir, ec)) {
                std::string ext = e.path().extension().string();
                std::transform(ext.begin(), ext.end(), ext.begin(), [](unsigned char ch) { return static_cast<char>(std::tolower(ch)); });
                if (e.is_regular_file(ec) && ext == ".wav") files.push_back(e.path());
            }
            std::sort(files.begin(), files.end());
            for (const fs::path& f : files) {
                Clip clip = readWav(f);
                if (!clip.empty()) mClips[c][a].push_back(std::move(clip)), mCount++, mOwned[c]++;
            }
        }
    }
}

VoiceAction VoicePack::resolve(int character, VoiceAction a) const {
    if (character < 0 || character >= static_cast<int>(mClips.size()) || a >= VoiceAction::Count) return VoiceAction::Count;
    const auto& mine = mClips[character];
    if (!mine[static_cast<int>(a)].empty()) return a;
    for (VoiceAction f : kVoiceActionFallback[static_cast<int>(a)])
        if (f != VoiceAction::Count && !mine[static_cast<int>(f)].empty()) return f;
    return VoiceAction::Count;
}

bool VoicePack::has(int character, VoiceAction a) const {
    std::lock_guard<std::mutex> g(mLock);
    return resolve(character, a) != VoiceAction::Count;
}

bool VoicePack::owns(int character) const {
    std::lock_guard<std::mutex> g(mLock);
    return character >= 0 && character < static_cast<int>(mOwned.size()) && mOwned[character] > 0;
}

void VoicePack::play(int character, VoiceAction a, u32 speaker, float gain) {
    std::lock_guard<std::mutex> g(mLock);
    if (character < 0 || character >= static_cast<int>(mClips.size()) || a >= VoiceAction::Count) return;
    a = resolve(character, a);
    if (a == VoiceAction::Count) return;
    const auto& set = mClips[character][static_cast<int>(a)];
    if (set.empty()) return;
    int pick = static_cast<int>(mRng() % set.size());
    if (set.size() > 1 && pick == mLast[1] && mLast[0] == static_cast<int>(a)) pick = (pick + 1) % static_cast<int>(set.size());
    mLast[0] = static_cast<int>(a), mLast[1] = pick;
    std::erase_if(mVoices, [speaker](const Voice& v) { return v.speaker == speaker; });
    mVoices.push_back({speaker, &set[pick], 0, gain});
}

bool VoicePack::hasWave(u64 key) const {
    std::lock_guard<std::mutex> g(mLock);
    return mWaves.count(key) != 0;
}

bool VoicePack::playWave(u64 key, const std::vector<u8>* bytes, int format, float rate, const s16* coefs, u32 speaker, float gain) {
    std::lock_guard<std::mutex> g(mLock);
    auto it = mWaves.find(key);
    if (it == mWaves.end()) {
        if (!bytes || rate < 1000.0f) return false;
        const std::vector<u8>& b = *bytes;
        std::vector<float> pcm;
        s32 h1 = 0, h2 = 0;
        if (format == 0 || format == 1) {
            const std::size_t block = format == 0 ? 9 : 5;
            for (std::size_t at = 0; at + block <= b.size(); at += block) {
                const s32 delta = 1 << (b[at] >> 4);
                const int idx = b[at] & 15;
                for (int i = 0; i < 16; i++) {
                    s32 n;
                    if (format == 0) {
                        n = (i & 1) ? (b[at + 1 + i / 2] & 15) : (b[at + 1 + i / 2] >> 4);
                        n = n >= 8 ? n - 16 : n;
                    } else {
                        n = (b[at + 1 + i / 4] >> (6 - (i & 3) * 2)) & 3;
                        n = (n >= 2 ? n - 4 : n) * 4;
                    }
                    const s64 v = (static_cast<s64>(delta * n) * 2048 + static_cast<s64>(h1) * coefs[idx * 2] + static_cast<s64>(h2) * coefs[idx * 2 + 1]) >> 11;
                    const s32 o = static_cast<s32>(std::clamp<s64>(v, -32768, 32767));
                    h2 = h1, h1 = o;
                    pcm.push_back(static_cast<float>(o) / 32768.0f);
                }
            }
        } else if (format == 2) {
            for (u8 v : b) pcm.push_back(static_cast<float>(static_cast<s8>(v)) / 128.0f);
        } else if (format == 3) {
            for (std::size_t i = 0; i + 1 < b.size(); i += 2) pcm.push_back(static_cast<float>(static_cast<s16>(b[i] << 8 | b[i + 1])) / 32768.0f);
        } else {
            return false;
        }
        // to 32 kHz
        const double step = rate / 32000.0;
        Clip out(static_cast<std::size_t>(pcm.size() / step));
        for (std::size_t i = 0; i < out.size(); i++) {
            const double at = i * step;
            const std::size_t k = static_cast<std::size_t>(at);
            const float t = static_cast<float>(at - k);
            out[i] = pcm[k] + (k + 1 < pcm.size() ? (pcm[k + 1] - pcm[k]) * t : 0.0f);
        }
        it = mWaves.emplace(key, std::move(out)).first;
    }
    std::erase_if(mVoices, [speaker](const Voice& v) { return v.speaker == speaker; });
    mVoices.push_back({speaker, &it->second, 0, gain});
    return true;
}

void VoicePack::setGain(u32 speaker, float gain) {
    std::lock_guard<std::mutex> g(mLock);
    for (Voice& v : mVoices)
        if (v.speaker == speaker) v.gain = gain;
}

void VoicePack::mix(s16* stereo, std::size_t frames, float gain) {
    std::lock_guard<std::mutex> g(mLock);
    for (Voice& vo : mVoices)
        for (std::size_t i = 0; i < frames && vo.pos < vo.clip->size(); i++, vo.pos++) {
            const float v = (*vo.clip)[vo.pos] * gain * vo.gain * 32767.0f;
            for (int ch = 0; ch < 2; ch++) stereo[i * 2 + ch] = static_cast<s16>(std::clamp(stereo[i * 2 + ch] + v, -32768.0f, 32767.0f));
        }
    std::erase_if(mVoices, [](const Voice& v) { return v.pos >= v.clip->size(); });
}

}  // namespace g2c
