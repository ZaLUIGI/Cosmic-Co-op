// Online co-op: the ENet session (coop_net.hpp).

#include "coop_net.hpp"

#ifdef _WIN32
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#endif
#include <enet/enet.h>
#ifdef _WIN32
#include <ws2tcpip.h>
#else
#include <netdb.h>
#endif

// ENet's one send of its datagrams goes through this when set (runtime/enet_send_hook.c)
extern "C" int (*g2c_enet_send_override)(ENetSocket, const ENetAddress*, const ENetBuffer*, size_t);

#include <SDL3/SDL_timer.h>

#include <algorithm>
#include <cmath>
#include <cctype>
#include <random>
#include <unordered_map>
#include <cstdio>
#include <cstdlib>
#include <cstring>

namespace g2c {

namespace {

// Which side needs the update, said to the player (the "Version mismatch" start is what the join screen tests for).
std::string mismatchText(unsigned host, unsigned you) {
    return host > you ? "Version mismatch: your friend has a newer version. Update from the main menu."
         : host < you ? "Version mismatch: your friend has an older version. Ask them to update."
                      : "Version mismatch";
}

// Session messages (channel 0).
enum Msg : u8 {
    kMsgHello = 1,    // joining player -> host: protocol, name, character, stage
    kMsgWelcome = 2,  // host -> joining player: protocol, their id, the player limit
    kMsgInfo = 3,     // a player's name, character and stage (either way; the host passes it on)
    kMsgLeave = 4,    // host -> everyone: a player left
    kMsgRefuse = 5,   // host -> joining player: why they can't join (text)
    kMsgQol = 7,      // host -> everyone: its gameplay options (kQolHost are followed), on join and on change
    // 8, 9 and 10 are CoopNet::kMsgParty, kMsgPartyReq and kMsgPartyEvent, 11 is kMsgChat (coop_net.hpp)
    kMsgSave = 6,     // host -> joining player: the host's save (file number, size, GameData.bin bytes)
    kMsgState = 16,   // channel 1: PlayerState
    kMsgWorld = 32,   // channel 2: a shared-world event (from, to, payload; coop_world.cpp)
    kMsgWorldFast = 33,  // channel 3: the same, unreliable (enemies' poses: a lost one is replaced by the next)
};

struct Writer {
    std::vector<u8> b;
    void u8_(u8 v) { b.push_back(v); }
    void u16_(u16 v) { u8_(static_cast<u8>(v)), u8_(static_cast<u8>(v >> 8)); }
    void u32_(u32 v) { u16_(static_cast<u16>(v)), u16_(static_cast<u16>(v >> 16)); }
    void f32_(float v) {
        u32 u;
        std::memcpy(&u, &v, 4);
        u32_(u);
    }
    void str(const std::string& s, std::size_t max) {
        const std::size_t n = std::min(s.size(), max - 1);
        u8_(static_cast<u8>(n));
        b.insert(b.end(), s.begin(), s.begin() + static_cast<std::ptrdiff_t>(n));
    }
};

struct Reader {
    const u8* p;
    std::size_t n, at = 0;
    bool ok = true;
    bool need(std::size_t k) {
        if (at + k > n) ok = false;
        return ok;
    }
    u8 u8_() { return need(1) ? p[at++] : 0; }
    u16 u16_() {
        const u16 lo = u8_();
        return static_cast<u16>(lo | (u8_() << 8));
    }
    u32 u32_() {
        const u32 lo = u16_();
        return lo | (static_cast<u32>(u16_()) << 16);
    }
    float f32_() {
        const u32 u = u32_();
        float v;
        std::memcpy(&v, &u, 4);
        return std::isfinite(v) ? v : 0.0f;
    }
    std::string str(std::size_t max) {
        const std::size_t len = u8_();
        if (len >= max || !need(len)) {
            ok = false;
            return {};
        }
        std::string s(reinterpret_cast<const char*>(p + at), len);
        at += len;
        // names are shown on screen: printable ASCII only
        for (char& c : s)
            if (static_cast<unsigned char>(c) < 0x20 || static_cast<unsigned char>(c) > 0x7E) c = '?';
        return s;
    }
};

std::vector<u8> encodeInfo(const CoopPlayerInfo& p) {
    Writer w;
    w.u8_(kMsgInfo);
    w.u8_(p.id);
    w.str(p.name, kCoopNameLen);
    w.u8_(p.characterId);
    w.str(p.galaxy, kCoopGalaxyLen);
    w.u32_(static_cast<u32>(p.scenario));
    w.u32_(p.standIns);
    w.u8_(p.toadColour);
    w.u8_(p.yoshiColour);
    w.u8_(p.bubbleCharacter);
    w.str(p.mods, kCoopModsLen);
    w.u16_(p.stars);
    return w.b;
}

bool decodeInfo(Reader& r, CoopPlayerInfo& p) {
    p.id = r.u8_();
    p.name = r.str(kCoopNameLen);
    p.characterId = r.u8_();
    p.galaxy = r.str(kCoopGalaxyLen);
    p.scenario = static_cast<s32>(r.u32_());
    p.standIns = r.u32_();
    p.toadColour = r.u8_();
    p.yoshiColour = r.u8_();
    p.bubbleCharacter = r.u8_();
    p.mods = r.str(kCoopModsLen);
    p.modsKnown = true;
    p.stars = r.u16_();
    p.present = true;
    return r.ok && p.id < kCoopMaxPlayers;
}

u64 nowNs() { return SDL_GetTicksNS(); }

// Session news on stdout, at once (a log read while the program runs, or after it was stopped).
template <typename... A>
void say(const char* fmt, A... a) {
    std::printf(fmt, a...);
    std::fflush(stdout);
}

// A player who joined through the relay, as the host's ENet sees them: 240.0.x.y (x.y the relay's
// id for them), an address that is never real. ENet's datagrams to it go to the relay instead,
// tagged with that id (CoopNetRelaySend), and the relay's tagged datagrams come in from it.
ENetAddress relayGuestAddress(u16 id) {
    ENetAddress a{};
    const u8 b[4] = {240, 0, static_cast<u8>(id >> 8), static_cast<u8>(id)};
    std::memcpy(&a.host, b, 4);
    a.port = 1;
    return a;
}
bool relayGuestId(const ENetAddress& a, u16& id) {
    u8 b[4];
    std::memcpy(b, &a.host, 4);
    if (b[0] != 240 || b[1] != 0) return false;
    id = static_cast<u16>(b[2] << 8 | b[3]);
    return true;
}

std::string addressText(const ENetAddress& a) {
    u16 id = 0;
    if (relayGuestId(a, id)) return "guest #" + std::to_string(id) + " through the room server";
    char ip[64] = {};
    enet_address_get_host_ip(&a, ip, sizeof ip);
    return std::string(ip) + ":" + std::to_string(a.port);
}

// "host" or "host:port" (an IPv4 address or a DNS name, looked up with getaddrinfo); defaultPort
// when no port is given. The relay's address is such a name behind a UDP tunnel.
bool resolveHostPort(const std::string& text, int defaultPort, ENetAddress& out) {
    std::string host = text;
    while (!host.empty() && host.back() == ' ') host.pop_back();
    while (!host.empty() && host.front() == ' ') host.erase(host.begin());
    int port = defaultPort;
    if (const std::size_t colon = host.rfind(':'); colon != std::string::npos) port = std::atoi(host.c_str() + colon + 1), host.resize(colon);
    if (host.empty() || port <= 0 || port > 65535) return false;
    addrinfo hints{};
    hints.ai_family = AF_INET;
    hints.ai_socktype = SOCK_DGRAM;
    addrinfo* res = nullptr;
    if (getaddrinfo(host.c_str(), nullptr, &hints, &res) != 0 || !res) return false;
    out.host = reinterpret_cast<const sockaddr_in*>(res->ai_addr)->sin_addr.s_addr;
    freeaddrinfo(res);
    out.port = static_cast<enet_uint16>(port);
    return true;
}

// The i-th of "a:1,b:2" (the room servers, tried in order); "" past the end.
std::string relayAt(const std::string& list, int i) {
    std::size_t at = 0;
    for (; i > 0; i--) {
        at = list.find(',', at);
        if (at == std::string::npos) return "";
        at++;
    }
    return list.substr(at, list.find(',', at) - at);
}

bool enetReady() {
    static const bool ok = [] {
        if (enet_initialize() != 0) return false;
        std::atexit(enet_deinitialize);
        return true;
    }();
    return ok;
}

// --- joint interpolation ---
void decodeJoint(const CoopJoint& j, float q[4], float t[3], float s[3]) {
    for (int i = 0; i < 4; i++) q[i] = j.q[i] / 32767.0f;
    for (int i = 0; i < 3; i++) t[i] = j.t[i] / 16.0f, s[i] = j.s[i] / 4096.0f;
}

s16 clampS16(float v) { return static_cast<s16>(std::lround(std::clamp(v, -32767.0f, 32767.0f))); }

CoopJoint encodeJoint(const float q[4], const float t[3], const float s[3]) {
    CoopJoint j{};
    const float l = std::sqrt(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]);
    for (int i = 0; i < 4; i++) j.q[i] = clampS16(l > 1e-6f ? q[i] / l * 32767.0f : (i == 3 ? 32767.0f : 0.0f));
    for (int i = 0; i < 3; i++) {
        j.t[i] = clampS16(t[i] * 16.0f);
        j.s[i] = static_cast<u16>(std::lround(std::clamp(s[i] * 4096.0f, 0.0f, 65535.0f)));
    }
    return j;
}

// Normalised lerp on the shorter arc (the frames are 1/60 s apart: as good as a slerp).
void nlerp(const float a[4], const float b[4], float t, float out[4]) {
    const float d = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    const float sb = d < 0 ? -1.0f : 1.0f;
    float l = 0;
    for (int i = 0; i < 4; i++) out[i] = a[i] + (b[i] * sb - a[i]) * t, l += out[i] * out[i];
    l = std::sqrt(l);
    for (int i = 0; i < 4; i++) out[i] = l > 1e-6f ? out[i] / l : (i == 3 ? 1.0f : 0.0f);
}

}  // namespace

std::vector<u8> CoopNet::encodeState(const PlayerState& s) {
    Writer w;
    w.b.reserve(64 + s.parts.size() * (kCoopArchiveLen + 2 + 60 * sizeof(CoopJoint)));
    w.u8_(kMsgState);
    w.u8_(s.playerId);
    w.u32_(s.tick);
    w.u8_(s.characterId);
    w.u8_(s.powerUpId);
    w.u8_(s.actionFlags);
    w.u8_(s.faceVariant);
    w.u8_(static_cast<u8>(std::min<std::size_t>(s.parts.size(), kCoopMaxParts)));
    for (float v : s.pos) w.f32_(v);
    for (float v : s.vel) w.f32_(v);
    for (float v : s.rotQuat) w.f32_(v);
    w.f32_(s.scale);
    w.u32_(s.bckAnimHash);
    w.f32_(s.bckFrame);
    const std::size_t sounds = std::min<std::size_t>(s.sounds.size(), kCoopMaxSounds);
    w.u8_(static_cast<u8>(sounds));
    for (std::size_t i = 0; i < sounds; i++) {
        const CoopSound& snd = s.sounds[i];
        w.u32_(snd.tick);
        w.u32_(snd.id);
        w.u8_(snd.level);
        for (s32 a : snd.arg) w.u32_(static_cast<u32>(a));
    }
    for (std::size_t p = 0; p < s.parts.size() && p < kCoopMaxParts; p++) {
        const CoopPart& part = s.parts[p];
        w.str(part.archive, kCoopArchiveLen);
        w.u8_(part.select);
        w.u32_(static_cast<u32>(part.hidden >> 32));
        w.u32_(static_cast<u32>(part.hidden));
        const u16 n = static_cast<u16>(std::min<std::size_t>(part.joints.size(), kCoopMaxJoints));
        w.u16_(n);
        for (u16 i = 0; i < n; i++) {
            const CoopJoint& j = part.joints[i];
            for (s16 v : j.q) w.u16_(static_cast<u16>(v));
            for (s16 v : j.t) w.u16_(static_cast<u16>(v));
            for (u16 v : j.s) w.u16_(v);
        }
    }
    return w.b;
}

bool CoopNet::decodeState(const u8* data, std::size_t size, PlayerState& s) {
    Reader r{data, size};
    if (r.u8_() != kMsgState) return false;
    s.playerId = r.u8_();
    s.tick = r.u32_();
    s.characterId = r.u8_();
    s.powerUpId = r.u8_();
    s.actionFlags = r.u8_();
    s.faceVariant = r.u8_();
    const u8 parts = r.u8_();
    for (float& v : s.pos) v = r.f32_();
    for (float& v : s.vel) v = r.f32_();
    for (float& v : s.rotQuat) v = r.f32_();
    s.scale = r.f32_();
    s.bckAnimHash = r.u32_();
    s.bckFrame = r.f32_();
    const u8 sounds = r.u8_();
    if (sounds > kCoopMaxSounds) return false;
    s.sounds.resize(sounds);
    for (CoopSound& snd : s.sounds) {
        snd.tick = r.u32_();
        snd.id = r.u32_();
        snd.level = r.u8_();
        for (s32& a : snd.arg) a = static_cast<s32>(r.u32_());
    }
    if (!r.ok || parts > kCoopMaxParts || s.playerId >= kCoopMaxPlayers) return false;
    s.parts.assign(parts, {});
    for (CoopPart& part : s.parts) {
        part.archive = r.str(kCoopArchiveLen);
        part.select = r.u8_();
        part.hidden = static_cast<u64>(r.u32_()) << 32;
        part.hidden |= r.u32_();
        const u16 n = r.u16_();
        if (!r.ok || n > kCoopMaxJoints || !r.need(static_cast<std::size_t>(n) * sizeof(CoopJoint))) return false;
        part.joints.resize(n);
        for (CoopJoint& j : part.joints) {
            for (s16& v : j.q) v = static_cast<s16>(r.u16_());
            for (s16& v : j.t) v = static_cast<s16>(r.u16_());
            for (u16& v : j.s) v = r.u16_();
        }
    }
    return r.ok;
}

namespace {
constexpr u8 kRoomRegister = 1, kRoomCode = 2, kRoomHeartbeat = 3, kRoomJoin = 4, kRoomJoinOk = 5, kRoomJoinFail = 6, kRoomGuest = 7, kRoomPunch = 8,
             kRoomData = 12;
constexpr u8 kRoomTryDirect = 1;      // JOIN_OK / GUEST_COMING flags: both players have real addresses
constexpr std::size_t kRoomDataHeader = 7;  // "G2CR", kRoomData, the guest's id
// ENet's datagrams at most this big, so with the relay's header (and a tunnel's) they never split
constexpr enet_uint32 kCoopMtu = 1200;
// (never destroyed: a session can end while the program exits, after other statics are gone)
std::unordered_map<ENetHost*, CoopNet*>& interceptOwners() {
    static auto* m = new std::unordered_map<ENetHost*, CoopNet*>;
    return *m;
}
std::unordered_map<ENetSocket, CoopNet*>& sendOwners() {  // hosts with a room: their socket
    static auto* m = new std::unordered_map<ENetSocket, CoopNet*>;
    return *m;
}
std::vector<u8> roomMsg(u8 type) { return {'G', '2', 'C', 'R', type}; }
void be16(std::vector<u8>& b, u16 v) { b.push_back(static_cast<u8>(v >> 8)), b.push_back(static_cast<u8>(v)); }
void be32(std::vector<u8>& b, u32 v) { be16(b, static_cast<u16>(v >> 16)), be16(b, static_cast<u16>(v)); }
u16 rd16(const u8* p) { return static_cast<u16>(p[0] << 8 | p[1]); }
u32 rd32(const u8* p) { return static_cast<u32>(rd16(p)) << 16 | rd16(p + 2); }
CoopNet::RoomAddr addressOf(const u8* ip, u16 port) {
    CoopNet::RoomAddr a;
    std::memcpy(&a.host, ip, 4);  // network order, as ENet keeps it
    a.port = port;
    return a;
}
ENetAddress toEnet(const CoopNet::RoomAddr& r) {
    ENetAddress a{};
    a.host = r.host, a.port = r.port;
    return a;
}
std::string ipText(const CoopNet::RoomAddr& r) {
    ENetAddress a = toEnet(r);
    char ip[64] = "?";
    enet_address_get_host_ip(&a, ip, sizeof ip);
    return ip;
}
}  // namespace

// ENet's datagrams to a guest that came through the relay (relayGuestAddress): to the relay, with
// the guest's id in front (kRoomData); every other datagram as ENet sends it.
struct CoopNetRelaySend {
    static int send(ENetSocket s, const ENetAddress* a, const ENetBuffer* b, size_t n) {
        u16 id = 0;
        if (!a || !relayGuestId(*a, id)) return enet_socket_send(s, a, b, n);
        const auto it = sendOwners().find(s);
        if (it == sendOwners().end() || !it->second->mRoom.relayKnown || n > ENET_BUFFER_MAXIMUM) return 0;  // nowhere to go: as if lost
        u8 head[kRoomDataHeader] = {'G', '2', 'C', 'R', kRoomData, static_cast<u8>(id >> 8), static_cast<u8>(id)};
        ENetBuffer bufs[ENET_BUFFER_MAXIMUM + 1];
        bufs[0].data = head, bufs[0].dataLength = sizeof head;
        for (size_t i = 0; i < n; i++) bufs[i + 1] = b[i];
        const ENetAddress relay = toEnet(it->second->mRoom.relay);
        const int sent = enet_socket_send(s, &relay, bufs, n + 1);
        return sent < static_cast<int>(sizeof head) ? 0 : sent - static_cast<int>(sizeof head);
    }
};

CoopNet::CoopNet() {
    g2c_enet_send_override = &CoopNetRelaySend::send;
    for (std::size_t i = 0; i < mRemotes.size(); i++) mRemotes[i].info.id = static_cast<u8>(i);
    for (int i = 0; i < kQolCount; i++) mHostQol[i].store(-1), mSentQol[i].store(-1);
    const char* lag = std::getenv("G2C_NET_LAG");
    const char* loss = std::getenv("G2C_NET_LOSS");
    if (lag || loss) setNetSim(lag ? std::atoi(lag) : 0, loss ? std::atoi(loss) : 0);
}

void CoopNet::setNetSim(int lagMs, int lossPercent) {
    mSimLagMs = std::clamp(lagMs, 0, 5000), mSimLossPercent = std::clamp(lossPercent, 0, 90);
    if (mSimLagMs || mSimLossPercent) say("[coop] simulated network: %d ms each way (+-20%%), %d%% lost\n", mSimLagMs, mSimLossPercent);
}

CoopNet::~CoopNet() { shutdown("closed"); }

void CoopNet::requestHost(int port, int maxPlayers, const CoopRules& rules, bool room) {
    std::lock_guard<std::mutex> g(mLock);
    mCommands.push_back({Cmd::Host, {}, port, maxPlayers, rules, room});
}

void CoopNet::setRelay(const std::string& hostPort) {
    std::lock_guard<std::mutex> g(mLock);
    if (!hostPort.empty()) mRelayAddr = hostPort;
}

void CoopNet::setForceRelay(bool on) {
    std::lock_guard<std::mutex> g(mLock);
    mForceRelay = on;
}

bool CoopNet::isRoomCode(const std::string& s) {
    static const std::string alphabet = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    if (s.size() != 6) return false;
    for (char c : s)
        if (alphabet.find(static_cast<char>(std::toupper(static_cast<unsigned char>(c)))) == std::string::npos) return false;
    return true;
}

CoopNet::JoinTarget CoopNet::parseJoinTarget(const std::string& text) {
    JoinTarget t;
    std::string v = text;
    while (!v.empty() && std::isspace(static_cast<unsigned char>(v.back()))) v.pop_back();
    while (!v.empty() && std::isspace(static_cast<unsigned char>(v.front()))) v.erase(v.begin());
    if (v.empty()) return t;
    if (isRoomCode(v)) {
        for (char c : v) t.code += static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
        t.ok = t.isCode = true;
        return t;
    }
    auto number = [](const std::string& n, int most, int& out) {
        if (n.empty() || n.size() > 5) return false;
        for (char c : n)
            if (c < '0' || c > '9') return false;
        out = std::atoi(n.c_str());
        return out <= most;
    };
    std::string host = v;
    int port = kCoopDefaultPort;
    if (const std::size_t colon = v.find(':'); colon != std::string::npos) {
        if (v.find(':', colon + 1) != std::string::npos || !number(v.substr(colon + 1), 65535, port) || port == 0) return t;
        host = v.substr(0, colon);
    }
    // dotted numbers: an IPv4 address, or its typo with the port as a fifth number
    std::vector<std::string> parts;
    for (std::size_t at = 0;;) {
        const std::size_t dot = host.find('.', at);
        parts.push_back(host.substr(at, dot == std::string::npos ? std::string::npos : dot - at));
        if (dot == std::string::npos) break;
        at = dot + 1;
    }
    bool allNumbers = true;
    for (const std::string& part : parts) {
        int n = 0;
        allNumbers = allNumbers && number(part, 65535, n);
    }
    if (allNumbers) {
        int n = 0;
        if (parts.size() == 5 && v.find(':') == std::string::npos && number(parts[4], 65535, port) && port > 0) {
            parts.pop_back();
            host = parts[0] + "." + parts[1] + "." + parts[2] + "." + parts[3];
        }
        if (parts.size() != 4) return t;
        for (const std::string& part : parts)
            if (!number(part, 255, n)) return t;
    } else {
        // a name: letters, digits, dots and hyphens
        for (char c : host)
            if (!std::isalnum(static_cast<unsigned char>(c)) && c != '.' && c != '-') return t;
        if (host.empty()) return t;
    }
    t.host = host, t.port = port, t.ok = true;
    return t;
}

void CoopNet::retryRoom() {
    std::lock_guard<std::mutex> g(mLock);
    mCommands.push_back({Cmd::RetryRoom});
}

void CoopNet::requestJoin(const std::string& address, int port) {
    std::lock_guard<std::mutex> g(mLock);
    mCommands.push_back({Cmd::Join, address, port, 0});
}

void CoopNet::requestDisconnect() {
    std::lock_guard<std::mutex> g(mLock);
    mCommands.push_back({Cmd::Disconnect});
}

void CoopNet::setName(const std::string& name) {
    std::string n;
    for (char c : name)
        if (static_cast<unsigned char>(c) >= 0x20 && static_cast<unsigned char>(c) <= 0x7E && n.size() < kCoopNameLen - 1) n += c;
    if (n.empty()) n = "Player";
    std::lock_guard<std::mutex> g(mLock);
    mName = n;
}

std::string CoopNet::name() {
    std::lock_guard<std::mutex> g(mLock);
    return mName;
}

std::vector<u8> CoopNet::encodeQol() const {
    Writer w;
    w.u8_(kMsgQol);
    for (const auto& v : mSentQol) w.u8_(static_cast<u8>(v.load(std::memory_order_relaxed)));
    return w.b;
}

void CoopNet::setHostQol(const std::array<int, kQolCount>& values) {
    if (mMode != CoopStatus::Mode::Hosting) return;
    bool same = true;
    for (int i = 0; i < kQolCount; i++) same &= mSentQol[i].load(std::memory_order_relaxed) == values[i];
    if (same) return;
    for (int i = 0; i < kQolCount; i++) mSentQol[i].store(values[i], std::memory_order_relaxed);
    broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), encodeQol(), true);
}

void CoopNet::setHostSave(std::vector<u8> gameData, int file) {
    std::lock_guard<std::mutex> g(mLock);
    mSaveBytes = std::move(gameData), mSaveFile = std::clamp(file, 1, 3);
}

bool CoopNet::takeHostSave(std::vector<u8>& gameData, int& file) {
    std::lock_guard<std::mutex> g(mLock);
    if (!mSaveArrived) return false;
    gameData = mSaveBytes, file = mSaveFile;
    return true;
}

bool CoopNet::hostSaveArrived() {
    std::lock_guard<std::mutex> g(mLock);
    return mSaveArrived;
}

bool CoopNet::joinRequested() {
    std::lock_guard<std::mutex> g(mLock);
    for (const Command& c : mCommands)
        if (c.cmd == Cmd::Join) return true;
    return mStatus.mode == CoopStatus::Mode::Joining || mStatus.mode == CoopStatus::Mode::Joined;
}

CoopStatus CoopNet::status() {
    std::lock_guard<std::mutex> g(mLock);
    return mStatus;
}

void CoopNet::publish() {
    CoopStatus s;
    s.mode = mMode;
    s.message = mMessage;
    s.roomCode = mRoom.code;
    s.relayed = mRoom.viaRelay;
    if (mMode == CoopStatus::Mode::Hosting && mRoom.wanted)
        s.room = !mRoom.code.empty()                                             ? CoopStatus::RoomState::Ready
                 : !mRoom.hosting || nowNs() - mRoom.startNs > 6000000000ull ? CoopStatus::RoomState::Unreachable
                                                                              : CoopStatus::RoomState::Connecting;
    s.localId = mLocalId;
    if (mHost && (mMode == CoopStatus::Mode::Hosting || mMode == CoopStatus::Mode::Joined)) {
        s.players.push_back(mLocal);
        for (const CoopRemote& r : mRemotes)
            if (r.info.present) s.players.push_back(r.info);
        std::sort(s.players.begin(), s.players.end(), [](const CoopPlayerInfo& a, const CoopPlayerInfo& b) { return a.id < b.id; });
    }
    if (mServer && mMode == CoopStatus::Mode::Joined) s.pingMs = s.pings[0] = static_cast<int>(mServer->roundTripTime);
    if (mMode == CoopStatus::Mode::Hosting)
        for (int i = 1; i < kCoopMaxPlayers; i++)
            if (mPeers[i]) s.pings[i] = static_cast<int>(mPeers[i]->roundTripTime);
    std::lock_guard<std::mutex> g(mLock);
    mStatus = std::move(s);
}

void CoopNet::shutdown(const std::string& why) {
    if (mHost) {
        if (mRouterPort) routerClose(mRouterPort), mRouterPort = 0;
        // (forgotten first: the disconnects below send, and this session is going)
        interceptOwners().erase(mHost);
        sendOwners().erase(mHost->socket);
        if (mServer) enet_peer_disconnect_now(mServer, 0);
        for (ENetPeer*& p : mPeers)
            if (p) enet_peer_disconnect_now(p, 0), p = nullptr;
        enet_host_flush(mHost);
        enet_host_destroy(mHost);
    }
    mHost = nullptr, mServer = nullptr;
    mRoom = Room{};
    for (CoopRemote& r : mRemotes) {
        const u8 id = r.info.id;
        r = CoopRemote{};
        r.info.id = id;
    }
    mWorld.clear(), mParty.clear();
    for (auto& t : mChatTimes) t.clear();
    mLocal.stars = 0;  // the Race scoreboard counts from the session's start
    for (int i = 0; i < kQolCount; i++) mHostQol[i].store(-1), mSentQol[i].store(-1);  // a guest gets its own values back
    mRosterVersion++;
    mMessage = why;
    if (mMode != CoopStatus::Mode::Hosting) {  // a joined player's copy of the host's save goes with the session
        std::lock_guard<std::mutex> g(mLock);
        if (mSaveArrived) mSaveBytes.clear(), mSaveArrived = false;
    }
}

void CoopNet::startHost(int port, int maxPlayers, const CoopRules& rules, bool room) {
    shutdown("");
    mRules = rules;
    if (!enetReady()) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Online play couldn't start. Restart the game and try again.";
        return;
    }
    mMaxPlayers = std::clamp(maxPlayers, 2, kCoopMaxPlayers);
    ENetAddress a{};
    a.host = ENET_HOST_ANY;
    a.port = static_cast<enet_uint16>(port);
    mHost = enet_host_create(&a, static_cast<size_t>(mMaxPlayers - 1), static_cast<size_t>(CoopChannel::Count), 0, 0);
    if (mHost) mHost->maximumPacketSize = kCoopMaxPacket;
    if (!mHost) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Couldn't start hosting. Close any other copy of the game and try again.";
        say("[coop] can't host on port %d\n", port);
        return;
    }
    mHost->mtu = kCoopMtu, mHost->maximumPacketSize = kCoopMaxPacket;
    mLocalId = 0;
    mLocal.id = 0, mLocal.present = true, mLocal.name = name();
    mMode = CoopStatus::Mode::Hosting;
    mMessage = "Hosting";
    if (room) {
        // a room code: the relay gives one (roomTick asks until it answers)
        mHost->intercept = &CoopNet::intercept;
        sendOwners()[mHost->socket] = this;
        mRoom.wanted = mRoom.hosting = true, mRoom.startNs = nowNs();
        mMessage += ", getting a room code...";
    }
    routerOpen(port), mRouterPort = port;  // UPnP: the router forwards the port by itself (asynchronous, may find none)
    say("[coop] Hosting on port %d%s, up to %d players, %s, stars %s\n", port, room ? ", getting a room code..." : "", mMaxPlayers, mRules.sharedCampaign ? "Shared Campaign" : "Free Roam",
        mRules.sharedStars ? "shared" : "race");
}

void CoopNet::startJoin(const std::string& address, int port) {
    shutdown("");
    if (!enetReady()) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Online play couldn't start. Restart the game and try again.";
        return;
    }
    ENetAddress a{};
    if (!resolveHostPort(address, port, a)) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Couldn't find that game. Check the code with your friend.";
        return;
    }
    mHost = enet_host_create(nullptr, 1, static_cast<size_t>(CoopChannel::Count), 0, 0);
    if (mHost) mHost->mtu = kCoopMtu, mHost->maximumPacketSize = kCoopMaxPacket;
    mServer = mHost ? enet_host_connect(mHost, &a, static_cast<size_t>(CoopChannel::Count), kCoopProtocol) : nullptr;
    if (!mServer) {
        if (mHost) enet_host_destroy(mHost), mHost = nullptr;
        mMode = CoopStatus::Mode::Failed, mMessage = "Couldn't connect. Check your internet and try again.";
        return;
    }
    mLocal.present = true, mLocal.name = name();
    mMode = CoopStatus::Mode::Joining;
    mMessage = "Joining...";
    mJoinStartNs = nowNs();
    say("[coop] Joining %s:%d...\n", address.c_str(), port);
}

void CoopNet::sendTo(ENetPeer* to, u8 channel, const std::vector<u8>& bytes, bool reliable) {
    if (!to || bytes.empty()) return;
    const enet_uint32 flags = reliable ? ENET_PACKET_FLAG_RELIABLE : ENET_PACKET_FLAG_UNRELIABLE_FRAGMENT;
    ENetPacket* p = enet_packet_create(bytes.data(), bytes.size(), flags);
    if (p && enet_peer_send(to, channel, p) != 0) enet_packet_destroy(p);
}

void CoopNet::broadcastExcept(ENetPeer* except, u8 channel, const std::vector<u8>& bytes, bool reliable) {
    for (ENetPeer* p : mPeers)
        if (p && p != except) sendTo(p, channel, bytes, reliable);
}

void CoopNet::sendInfo(ENetPeer* to, const CoopPlayerInfo& p) { sendTo(to, static_cast<u8>(CoopChannel::Session), encodeInfo(p), true); }

void CoopNet::setPlayer(const CoopPlayerInfo& p) {
    if (p.id >= kCoopMaxPlayers || p.id == mLocalId) return;
    CoopRemote& r = mRemotes[p.id];
    const bool added = !r.info.present, changed = added || r.info.characterId != p.characterId;
    if (r.info.galaxy != p.galaxy || r.info.scenario != p.scenario) r.states.clear(), r.playTick = -1, r.sounds.clear(), r.soundStarted = false;
    // their mods, first heard or changed, against this player's: a line naming what differs
    if (p.modsKnown && (!r.info.modsKnown || r.info.mods != p.mods)) {
        auto names = [](const std::string& list) {
            std::vector<std::string> out;
            for (std::size_t i = 0; i <= list.size();) {
                std::size_t j = list.find('|', i);
                if (j == std::string::npos) j = list.size();
                if (j > i) out.push_back(list.substr(i, j - i));
                i = j + 1;
            }
            return out;
        };
        const std::vector<std::string> theirs = names(p.mods), mine = names(mLocal.mods);
        auto only = [](const std::vector<std::string>& a, const std::vector<std::string>& b) {
            std::string out;
            for (const std::string& n : a)
                if (std::find(b.begin(), b.end(), n) == b.end()) out += (out.empty() ? "" : ", ") + n;
            return out;
        };
        const std::string theyOnly = only(theirs, mine), youOnly = only(mine, theirs);
        if (!theyOnly.empty() || !youOnly.empty()) {
            std::string note = p.name + " has other mods than you (";
            if (!theyOnly.empty()) note += "they have " + theyOnly + (youOnly.empty() ? "" : "; ");
            if (!youOnly.empty()) note += "you have " + youOnly;
            mNotes.push_back(note + "): things may look different between you");
            if (mNotes.size() > 16) mNotes.erase(mNotes.begin());
            say("[coop] %s\n", mNotes.back().c_str());
        }
    }
    r.info = p;
    r.info.present = true;
    if (changed) mRosterVersion++;
    if (added) say("[coop] %s joined (player %d)\n", p.name.c_str(), p.id);
}

void CoopNet::removePlayer(u8 id) {
    if (id >= kCoopMaxPlayers || !mRemotes[id].info.present) return;
    say("[coop] %s left\n", mRemotes[id].info.name.c_str());
    mRemotes[id] = CoopRemote{};
    mRemotes[id].info.id = id;
    mRosterVersion++;
}

void CoopNet::setLocalInfo(u8 characterId, const std::string& galaxy, s32 scenario, u32 standIns, u8 toadColour, u8 yoshiColour, u8 bubbleCharacter) {
    const std::string n = name();
    if (mLocal.characterId == characterId && mLocal.galaxy == galaxy && mLocal.scenario == scenario && mLocal.name == n && mLocal.standIns == standIns &&
        mLocal.toadColour == toadColour && mLocal.yoshiColour == yoshiColour && mLocal.bubbleCharacter == bubbleCharacter)
        return;
    if (mLocal.galaxy != galaxy || mLocal.scenario != scenario) {
        std::lock_guard<std::mutex> g(mWhereLock);
        mWhere = galaxy, mWhereScenario = scenario;
    }
    mLocal.characterId = characterId, mLocal.galaxy = galaxy, mLocal.scenario = scenario, mLocal.name = n, mLocal.standIns = standIns;
    mLocal.toadColour = toadColour, mLocal.yoshiColour = yoshiColour, mLocal.bubbleCharacter = bubbleCharacter;
    mLocal.id = mLocalId, mLocal.present = true;
    if (mMode == CoopStatus::Mode::Hosting) broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), encodeInfo(mLocal), true);
    if (mMode == CoopStatus::Mode::Joined) sendInfo(mServer, mLocal);
}

void CoopNet::addLocalStar() {
    mLocal.stars++;
    if (mMode == CoopStatus::Mode::Hosting) broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), encodeInfo(mLocal), true);
    if (mMode == CoopStatus::Mode::Joined) sendInfo(mServer, mLocal);
}

void CoopNet::sendState(const PlayerState& s) {
    if (!active()) return;
    std::vector<u8> bytes = encodeState(s);
    bytes[1] = mLocalId;
    if (mMode == CoopStatus::Mode::Hosting)
        broadcastExcept(nullptr, static_cast<u8>(CoopChannel::State), bytes, false);
    else
        sendTo(mServer, static_cast<u8>(CoopChannel::State), bytes, false);
    mLastState = std::move(bytes);
}

void CoopNet::resendState() {
    // (its tick isn't newer: the others only note they heard from this player, and keep their pose)
    if (!active() || mLastState.empty()) return;
    if (mMode == CoopStatus::Mode::Hosting)
        broadcastExcept(nullptr, static_cast<u8>(CoopChannel::State), mLastState, false);
    else
        sendTo(mServer, static_cast<u8>(CoopChannel::State), mLastState, false);
}

void CoopNet::sendWorld(const std::vector<u8>& payload, u8 to, bool actors, bool reliable) {
    if (!active() || payload.empty()) return;
    const u8 ch = static_cast<u8>(actors || !reliable ? CoopChannel::Actors : CoopChannel::World);
    Writer w;
    w.u8_(reliable ? kMsgWorld : kMsgWorldFast);
    w.u8_(mLocalId);
    w.u8_(to);
    w.b.insert(w.b.end(), payload.begin(), payload.end());
    if (mMode == CoopStatus::Mode::Hosting) {
        if (to == kCoopEveryone) broadcastExcept(nullptr, ch, w.b, reliable);
        else if (to < kCoopMaxPlayers) sendTo(mPeers[to], ch, w.b, reliable);
    } else {
        sendTo(mServer, ch, w.b, reliable);
    }
}

void CoopNet::sendParty(u8 type, const std::vector<u8>& payload) {
    if (!active()) return;
    Writer w;
    w.u8_(type);
    w.b.insert(w.b.end(), payload.begin(), payload.end());
    if (mMode == CoopStatus::Mode::Hosting) broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), w.b, true);
    else sendTo(mServer, static_cast<u8>(CoopChannel::Session), w.b, true);
}

void CoopNet::takeParty(std::vector<PartyMsg>& out) {
    out.assign(mParty.begin(), mParty.end());
    mParty.clear();
}

void CoopNet::sendChat(const std::string& text) {
    std::lock_guard<std::mutex> g(mLock);
    mChatOut.push_back(text);
    if (mChatOut.size() > 16) mChatOut.erase(mChatOut.begin());
}

void CoopNet::takeChat(std::vector<ChatMsg>& out) {
    std::lock_guard<std::mutex> g(mLock);
    out.swap(mChatIn);
    mChatIn.clear();
}

// A chat line off the wire: no control characters, at most kChatMaxBytes, cut at a character's start.
static std::string cleanChat(const u8* p, std::size_t n) {
    std::string s;
    std::size_t i = 0;
    for (; i < n && s.size() < CoopNet::kChatMaxBytes; i++)
        if (p[i] >= 0x20 && p[i] != 0x7F) s += static_cast<char>(p[i]);
    if (i < n && (p[i] & 0xC0) == 0x80) {  // cut inside a multi-byte character: drop it whole
        while (!s.empty() && (static_cast<u8>(s.back()) & 0xC0) == 0x80) s.pop_back();
        if (!s.empty() && static_cast<u8>(s.back()) >= 0xC0) s.pop_back();
    }
    return s;
}

void CoopNet::takeWorld(std::vector<CoopWorldEvent>& out) {
    out.assign(mWorld.begin(), mWorld.end());
    mWorld.clear(), mWorldBytes = 0;
}

void CoopNet::receive(ENetPeer* from, u8 channel, const u8* data, std::size_t size) {
    if (size == 0) return;
    const bool hosting = mMode == CoopStatus::Mode::Hosting;
    const u8 fromId = hosting ? static_cast<u8>(reinterpret_cast<std::uintptr_t>(from->data)) : 0;
    Reader r{data, size};
    const u8 type = r.u8_();
    if (channel == static_cast<u8>(CoopChannel::State) && type == kMsgState) {
        PlayerState s;
        if (!decodeState(data, size, s)) return;
        if (hosting) {
            if (fromId == 0 || fromId >= kCoopMaxPlayers || mPeers[fromId] != from) return;
            s.playerId = fromId;  // a player speaks for themself only
            std::vector<u8> fwd(data, data + size);
            fwd[1] = fromId;
            broadcastExcept(from, channel, fwd, false);
        }
        if (s.playerId == mLocalId || s.playerId >= kCoopMaxPlayers) return;
        CoopRemote& rem = mRemotes[s.playerId];
        if (!rem.info.present) return;
        rem.lastHeardNs = nowNs();
        if (!rem.states.empty() && s.tick <= rem.states.back().tick) {
            if (rem.states.back().tick - s.tick > 600) rem.states.clear(), rem.playTick = -1, rem.sounds.clear(), rem.soundStarted = false;  // they restarted
            else return;  // late
        }
        // its sounds: each tick's once (one-shot ones come again in the next two states)
        u32 newest = rem.soundTick;
        for (const CoopSound& snd : s.sounds) {
            if (rem.soundStarted && snd.tick <= rem.soundTick) continue;
            rem.sounds.push_back(snd);
            newest = std::max(newest, snd.tick);
        }
        rem.soundTick = std::max(newest, s.tick), rem.soundStarted = true;
        while (rem.sounds.size() > 64) rem.sounds.pop_front();
        s.sounds.clear();
        rem.states.push_back(std::move(s));
        while (rem.states.size() > 12) rem.states.pop_front();
        return;
    }
    if ((channel == static_cast<u8>(CoopChannel::World) || channel == static_cast<u8>(CoopChannel::Actors)) && (type == kMsgWorld || type == kMsgWorldFast) && size >= 3) {
        const bool reliable = type == kMsgWorld;
        if (size > kCoopMaxWorldPayload) return;  // (a real event is far smaller)
        CoopWorldEvent e;
        e.from = data[1], e.to = data[2];
        e.payload.assign(data + 3, data + size);
        if (hosting) {
            if (fromId == 0 || fromId >= kCoopMaxPlayers || mPeers[fromId] != from) return;
            e.from = fromId;  // a player speaks for themself only
            std::vector<u8> fwd(data, data + size);
            fwd[1] = fromId;
            if (e.to == kCoopEveryone) broadcastExcept(from, channel, fwd, reliable);
            else if (e.to != mLocalId && e.to < kCoopMaxPlayers) sendTo(mPeers[e.to], channel, fwd, reliable);
        }
        if (e.from == mLocalId || (e.to != kCoopEveryone && e.to != mLocalId)) return;
        mWorldBytes += e.payload.size();
        mWorld.push_back(std::move(e));
        while (mWorld.size() > 4096 || mWorldBytes > kCoopMaxWorldQueueBytes) mWorldBytes -= mWorld.front().payload.size(), mWorld.pop_front();
        return;
    }
    if (channel != static_cast<u8>(CoopChannel::Session)) return;
    if (hosting) {
        if (type == kMsgHello) {
            if (from->data) return;  // (this connection already has its slot)
            const u32 protocol = r.u32_();
            CoopPlayerInfo p;
            p.name = r.str(kCoopNameLen);
            p.characterId = r.u8_();
            p.galaxy = r.str(kCoopGalaxyLen);
            p.scenario = static_cast<s32>(r.u32_());
            p.toadColour = r.u8_();
            p.yoshiColour = r.u8_();
            p.bubbleCharacter = r.u8_();
            auto refuse = [&](const std::string& why) {
                say("[coop] refused %s from %s: %s\n", p.name.c_str(), addressText(from->address).c_str(), why.c_str());
                Writer w;
                w.u8_(kMsgRefuse);
                w.str(why, 64);
                sendTo(from, channel, w.b, true);
                enet_peer_disconnect_later(from, 0);
            };
            if (!r.ok || protocol != kCoopProtocol)
                return refuse("Version mismatch (Host v" + std::to_string(kCoopProtocol) + " vs You v" + std::to_string(protocol) + ")");
            u8 id = 0;
            for (u8 i = 1; i < mMaxPlayers && !id; i++)
                if (!mPeers[i] && !mRemotes[i].info.present) id = i;
            if (!id) return refuse("the session is full");
            from->data = reinterpret_cast<void*>(static_cast<std::uintptr_t>(id));
            mPeers[id] = from;
            p.id = id, p.present = true;
            Writer w;
            w.u8_(kMsgWelcome);
            w.u32_(kCoopProtocol);
            w.u8_(id);
            w.u8_(static_cast<u8>(mMaxPlayers));
            w.u8_(mRules.sharedCampaign);
            w.u8_(mRules.sharedStars);
            w.u8_(mRules.interaction);
            sendTo(from, channel, w.b, true);
            sendTo(from, channel, encodeQol(), true);  // (255 for an option not said yet: the receiver skips it)
            {
                Writer sv;
                sv.u8_(kMsgSave);
                std::lock_guard<std::mutex> g(mLock);
                sv.u8_(static_cast<u8>(mSaveFile));
                sv.u32_(static_cast<u32>(mSaveBytes.size()));
                sv.b.insert(sv.b.end(), mSaveBytes.begin(), mSaveBytes.end());
                sendTo(from, channel, sv.b, true);
                say("[coop] sent %s the host's save (file %d, %u bytes)\n", p.name.c_str(), mSaveFile, static_cast<unsigned>(mSaveBytes.size()));
            }
            sendInfo(from, mLocal);
            for (const CoopRemote& o : mRemotes)
                if (o.info.present) sendInfo(from, o.info);
            setPlayer(p);
            broadcastExcept(from, channel, encodeInfo(p), true);
            say("[coop] %s connected from %s\n", p.name.c_str(), addressText(from->address).c_str());
        } else if (type == kMsgInfo) {
            CoopPlayerInfo p;
            if (!decodeInfo(r, p) || fromId == 0 || mPeers[fromId] != from) return;
            p.id = fromId;
            setPlayer(p);
            broadcastExcept(from, channel, encodeInfo(p), true);
        } else if (type == kMsgChat && fromId != 0 && fromId < kCoopMaxPlayers && mPeers[fromId] == from) {
            // the sender is the connection's player, whatever the packet says; at most 5 lines in 5 s
            std::deque<u64>& times = mChatTimes[fromId];
            const u64 now = nowNs();
            while (!times.empty() && now - times.front() > 5000000000ull) times.pop_front();
            const std::string text = cleanChat(data + 2, size > 2 ? size - 2 : 0);
            if (times.size() >= 5 || text.empty()) return;
            times.push_back(now);
            std::vector<u8> fwd{kMsgChat, fromId};
            fwd.insert(fwd.end(), text.begin(), text.end());
            broadcastExcept(from, channel, fwd, true);
            std::lock_guard<std::mutex> g(mLock);
            mChatIn.push_back({fromId, text});
            if (mChatIn.size() > 64) mChatIn.erase(mChatIn.begin());
        } else if (type == kMsgPartyReq && fromId != 0 && fromId < kCoopMaxPlayers && mPeers[fromId] == from && size <= 256 &&
                   std::count_if(mParty.begin(), mParty.end(), [&](const PartyMsg& m) { return m.from == fromId; }) < 16) {
            // (16 waiting per player at most: one flooding the queue can't push out the others' "loaded")
            mParty.push_back({type, fromId, std::vector<u8>(data + 1, data + size)});
            while (mParty.size() > 256) mParty.pop_front();
        }
        return;
    }
    // joined
    if (type == kMsgWelcome) {
        const u32 protocol = r.u32_();
        const u8 id = r.u8_();
        const u8 most = r.u8_();
        mRules.sharedCampaign = r.u8_();
        mRules.sharedStars = r.u8_();
        mRules.interaction = r.u8_();
        if (!r.ok || protocol != kCoopProtocol || id == 0 || id >= kCoopMaxPlayers) {
            shutdown(mismatchText(protocol, kCoopProtocol));
            mMode = CoopStatus::Mode::Failed;
            return;
        }
        mLocalId = id;
        mLocal.id = id;
        mMaxPlayers = std::clamp<int>(most, 2, kCoopMaxPlayers);
        mMode = CoopStatus::Mode::Joined;
        mMessage = "Connected";
        say("[coop] Joined %s as player %d\n", addressText(from->address).c_str(), id);
    } else if (type == kMsgInfo) {
        CoopPlayerInfo p;
        if (decodeInfo(r, p)) setPlayer(p);
    } else if (type == kMsgSave) {
        const u8 file = r.u8_();
        const u32 n = r.u32_();
        if (!r.ok || n > (1u << 20) || !r.need(n)) return;
        std::lock_guard<std::mutex> g(mLock);
        mSaveBytes.assign(data + r.at, data + r.at + n);
        mSaveFile = std::clamp<int>(file, 1, 3), mSaveArrived = true;
        say("[coop] the host's save came: file %d, %u bytes\n", mSaveFile, n);
    } else if (type == kMsgQol) {
        for (int i = 0; i < kQolCount; i++) {
            const int v = r.u8_();
            if (!r.ok || !qolHostDecides(i) || v >= kQolTable[i].count) continue;
            if (mHostQol[i].exchange(v) != v) say("[qol] host: %s = %s\n", kQolTable[i].key, kQolTable[i].ids[v]);
        }
    } else if ((type == kMsgParty || type == kMsgPartyEvent) && size <= 512) {
        mParty.push_back({type, 0, std::vector<u8>(data + 1, data + size)});
        while (mParty.size() > 256) mParty.pop_front();
    } else if (type == kMsgChat && size > 2) {
        const u8 who = data[1];
        const std::string text = cleanChat(data + 2, size - 2);
        if (who >= kCoopMaxPlayers || who == mLocalId || text.empty()) return;
        std::lock_guard<std::mutex> g(mLock);
        mChatIn.push_back({who, text});
        if (mChatIn.size() > 64) mChatIn.erase(mChatIn.begin());
    } else if (type == kMsgLeave) {
        removePlayer(r.u8_());
    } else if (type == kMsgRefuse) {
        const std::string why = r.str(64);
        unsigned hostV = 0, youV = 0;
        const bool counted = std::sscanf(why.c_str(), "Version mismatch (Host v%u vs You v%u)", &hostV, &youV) == 2;
        shutdown(counted ? mismatchText(hostV, youV)
                 : why.rfind("Version mismatch", 0) == 0 ? why
                 : why == "different game version" ? "Version mismatch (the host runs an older build)"
                                                   : "The host refused: " + why);
        mMode = CoopStatus::Mode::Failed;
    }
}

void CoopNet::poll() {
    std::deque<Command> cmds;
    {
        std::lock_guard<std::mutex> g(mLock);
        cmds.swap(mCommands);
    }
    for (const Command& c : cmds) {
        if (c.cmd == Cmd::Host) startHost(c.port, c.maxPlayers, c.rules, c.room);
        if (c.cmd == Cmd::Join && isRoomCode(c.address)) startJoinRoom(c.address);
        else if (c.cmd == Cmd::Join) startJoin(c.address, c.port);
        if (c.cmd == Cmd::Disconnect) shutdown("Disconnected"), mMode = CoopStatus::Mode::Off;
        if (c.cmd == Cmd::RetryRoom && mHost && mMode == CoopStatus::Mode::Hosting && mRoom.wanted && mRoom.code.empty()) {
            mRoom.hosting = true, mRoom.relayKnown = false, mRoom.startNs = nowNs(), mRoom.nextSendNs = 0;
            mRoom.relayIx = 0, mRoom.notFound = false;
            mMessage = "Hosting, getting a room code...";
            say("[coop] asking the room server (%s) for a code again\n", relayAt(mRelayAddr, 0).c_str());
        }
    }
    if (!mHost) {
        // (a session that just ended is published too: the poll that ended it may not have)
        if (!cmds.empty() || mStatus.mode != mMode || mStatus.message != mMessage) publish();
        return;
    }
    roomTick();
    {
        std::vector<std::string> chat;
        {
            std::lock_guard<std::mutex> g(mLock);
            chat.swap(mChatOut);
        }
        // (the host's own lines go out as player 0; a guest's carry no sender: the host decides it)
        for (const std::string& t : chat) {
            if (!active()) break;
            std::vector<u8> w{kMsgChat, mLocalId};
            w.insert(w.end(), t.begin(), t.begin() + static_cast<std::ptrdiff_t>(std::min(t.size(), kChatMaxBytes)));
            if (mMode == CoopStatus::Mode::Hosting) broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), w, true);
            else sendTo(mServer, static_cast<u8>(CoopChannel::Session), w, true);
        }
    }
    ENetEvent ev;
    int guard = 0;
    while (mHost && guard++ < 512 && enet_host_service(mHost, &ev, 0) > 0) {
        switch (ev.type) {
        case ENET_EVENT_TYPE_CONNECT:
            if (mMode == CoopStatus::Mode::Joining && ev.peer == mServer) {
                Writer w;
                w.u8_(kMsgHello);
                w.u32_(kCoopProtocol);
                w.str(mLocal.name, kCoopNameLen);
                w.u8_(mLocal.characterId);
                w.str(mLocal.galaxy, kCoopGalaxyLen);
                w.u32_(static_cast<u32>(mLocal.scenario));
                w.u8_(mLocal.toadColour);
                w.u8_(mLocal.yoshiColour);
                w.u8_(mLocal.bubbleCharacter);
                sendTo(mServer, static_cast<u8>(CoopChannel::Session), w.b, true);
            } else if (mMode == CoopStatus::Mode::Hosting) {
                say("[coop] join attempt from %s\n", addressText(ev.peer->address).c_str());
                ev.peer->data = nullptr;  // an id once it says hello
                enet_peer_timeout(ev.peer, 0, 4000, 10000);
            }
            break;
        case ENET_EVENT_TYPE_RECEIVE:
            if (!mSimLagMs && !mSimLossPercent) {
                receive(ev.peer, ev.channelID, ev.packet->data, ev.packet->dataLength);
            } else {
                // setNetSim: held, or lost
                static std::mt19937 rng(12345);
                const bool reliable = (ev.packet->flags & ENET_PACKET_FLAG_RELIABLE) != 0;
                const bool lost = std::uniform_int_distribution<int>(0, 99)(rng) < mSimLossPercent;
                if (!lost || reliable) {
                    const double jitter = std::uniform_real_distribution<double>(0.8, 1.2)(rng);
                    u64 at = nowNs() + static_cast<u64>(mSimLagMs * jitter * 1e6) + (lost ? static_cast<u64>(mSimLagMs * 2e6) : 0);
                    if (reliable && ev.channelID < mHeldReliableUntil.size()) at = mHeldReliableUntil[ev.channelID] = std::max(at, mHeldReliableUntil[ev.channelID]);
                    mHeld.emplace(at, HeldPacket{ev.peer, ev.channelID, std::vector<u8>(ev.packet->data, ev.packet->data + ev.packet->dataLength)});
                }
            }
            enet_packet_destroy(ev.packet);
            break;
        case ENET_EVENT_TYPE_DISCONNECT:
            if (mMode == CoopStatus::Mode::Hosting) {
                const u8 id = static_cast<u8>(reinterpret_cast<std::uintptr_t>(ev.peer->data));
                for (u8 i = 1; i < kCoopMaxPlayers; i++)
                    if (mPeers[i] == ev.peer && i != id) mPeers[i] = nullptr, removePlayer(i);  // (every slot this connection held)
                if (id > 0 && id < kCoopMaxPlayers && mPeers[id] == ev.peer) {
                    mPeers[id] = nullptr;
                    removePlayer(id);
                    Writer w;
                    w.u8_(kMsgLeave);
                    w.u8_(id);
                    broadcastExcept(nullptr, static_cast<u8>(CoopChannel::Session), w.b, true);
                }
            } else if (ev.peer == mServer) {
                const bool wasJoined = mMode == CoopStatus::Mode::Joined;
                mServer = nullptr;
                const bool refused = mMessage.rfind("The host refused", 0) == 0 || mMessage.rfind("Version mismatch", 0) == 0;
                shutdown(wasJoined ? "The host closed the session"
                         : refused ? mMessage
                                   : std::string("Couldn't connect to your friend's game. Try again in a moment."));
                mMode = CoopStatus::Mode::Failed;
                say("[coop] %s\n", mMessage.c_str());
            }
            break;
        default: break;
        }
    }
    // setNetSim: the held packets whose time has come (a connection that has gone: theirs dropped)
    for (const u64 now = nowNs(); mHost && !mHeld.empty() && mHeld.begin()->first <= now;) {
        HeldPacket h = std::move(mHeld.begin()->second);
        mHeld.erase(mHeld.begin());
        if (h.peer && h.peer->state == ENET_PEER_STATE_CONNECTED) receive(h.peer, h.channel, h.data.data(), h.data.size());
    }
    if (!mHost) mHeld.clear();
    if (mHost) enet_host_flush(mHost);
    // G2C_COOP_LOG=1 (testing): each connection's packets sent and lost, every 10 seconds
    static const bool trace = std::getenv("G2C_COOP_LOG") != nullptr;
    static u64 lastStats = 0;
    if (trace && mHost && nowNs() - lastStats > 10000000000ull) {
        lastStats = nowNs();
        for (std::size_t i = 0; i < mHost->peerCount; i++) {
            const ENetPeer& pe = mHost->peers[i];
            if (pe.state != ENET_PEER_STATE_CONNECTED) continue;
            say("[coop] link %s: %u packets sent, %u lost (ENet's last 10 s), ping %u ms%s\n", addressText(pe.address).c_str(), pe.packetsSent, pe.packetsLost,
                pe.roundTripTime, mRoom.viaRelay ? " (through the relay)" : "");
        }
    }
    // players silent for a long time (the host relays a leave; a direct timeout is a backstop)
    for (CoopRemote& r : mRemotes)
        if (r.info.present && !r.states.empty() && nowNs() - r.lastHeardNs > 3000000000ull) r.states.clear(), r.playTick = -1, r.sounds.clear(), r.soundStarted = false;
    static u64 lastPublish = 0;
    if (!cmds.empty() || nowNs() - lastPublish > 250000000ull) publish(), lastPublish = nowNs();
}

void CoopNet::takeSounds(u8 id, std::vector<CoopSound>& out) {
    out.clear();
    if (id >= kCoopMaxPlayers) return;
    CoopRemote& r = mRemotes[id];
    if (r.playTick < 0) return;
    while (!r.sounds.empty() && r.sounds.front().tick <= r.playTick) {
        // (sounds far behind playback, after a stall: dropped rather than played all at once)
        if (r.sounds.front().tick + 30 >= r.playTick) out.push_back(r.sounds.front());
        r.sounds.pop_front();
    }
}

bool CoopNet::sample(u8 id, PlayerState& out) {
    if (id >= kCoopMaxPlayers) return false;
    CoopRemote& r = mRemotes[id];
    if (!r.info.present || r.states.empty()) return false;
    // Playback runs two frames (33 ms) behind the newest state, one frame per call, eased back
    // towards that point when packets bunch up or thin out; a big gap snaps.
    const double target = static_cast<double>(r.states.back().tick) - 2.0;
    if (r.playTick < 0 || std::fabs(r.playTick - target) > 10) r.playTick = target;
    else r.playTick += 1.0 + std::clamp((target - r.playTick) * 0.1, -0.5, 0.5);
    const PlayerState* a = &r.states.front();
    const PlayerState* b = nullptr;
    for (const PlayerState& s : r.states) {
        if (s.tick <= r.playTick) a = &s;
        else {
            b = &s;
            break;
        }
    }
    if (!b || a->tick >= b->tick || r.playTick <= a->tick) {
        out = r.playTick <= a->tick || !b ? *a : *b;
        return true;
    }
    const float t = static_cast<float>((r.playTick - a->tick) / static_cast<double>(b->tick - a->tick));
    out = t < 0.5f ? *a : *b;  // flags, character, power-up: the nearer one
    for (int i = 0; i < 3; i++) out.pos[i] = a->pos[i] + (b->pos[i] - a->pos[i]) * t, out.vel[i] = a->vel[i] + (b->vel[i] - a->vel[i]) * t;
    nlerp(a->rotQuat, b->rotQuat, t, out.rotQuat);
    out.scale = a->scale + (b->scale - a->scale) * t;
    out.bckFrame = a->bckAnimHash == b->bckAnimHash ? a->bckFrame + (b->bckFrame - a->bckFrame) * t : out.bckFrame;
    if (a->parts.size() == b->parts.size()) {
        for (std::size_t p = 0; p < a->parts.size(); p++) {
            const CoopPart &pa = a->parts[p], &pb = b->parts[p];
            if (pa.archive != pb.archive || pa.joints.size() != pb.joints.size()) continue;
            CoopPart& po = out.parts[p];
            po.archive = pa.archive;
            po.joints.resize(pa.joints.size());
            for (std::size_t j = 0; j < pa.joints.size(); j++) {
                float qa[4], ta[3], sa[3], qb[4], tb[3], sb[3], q[4], tt[3], ss[3];
                decodeJoint(pa.joints[j], qa, ta, sa);
                decodeJoint(pb.joints[j], qb, tb, sb);
                nlerp(qa, qb, t, q);
                for (int k = 0; k < 3; k++) tt[k] = ta[k] + (tb[k] - ta[k]) * t, ss[k] = sa[k] + (sb[k] - sa[k]) * t;
                po.joints[j] = encodeJoint(q, tt, ss);
            }
        }
    }
    return true;
}

// ---- Room codes (tools/coop_relay) -------------------------------------------------------------
// Control messages: "G2CR", a type byte, big-endian fields. To the relay: 1 HOST_REGISTER,
// 3 HOST_HEARTBEAT {code}, 4 JOIN {code, nonce}; from it: 2 ROOM {code}, 5 JOIN_OK {nonce, host ip,
// host port, guest id, flags}, 6 JOIN_FAIL {nonce, reason}, 7 GUEST_COMING {guest ip, guest port,
// guest id, flags}. Between players: 8 PUNCH {nonce} (opens each NAT to the other). Everything goes
// to the relay's one UDP port. A guest who can't connect directly within 2 seconds (or at once, when
// the relay says a direct try is pointless: a UDP tunnel hides real addresses) sends
// ENet's datagrams to the relay unchanged; the host gets them as 12 DATA {guest id, datagram} and
// answers the same way (CoopNetRelaySend), the relay passing them on.

int CoopNet::intercept(ENetHost* host, ENetEvent*) {
    if (host->receivedDataLength < 5 || std::memcmp(host->receivedData, "G2CR", 4) != 0) return 0;
    const auto it = interceptOwners().find(host);
    if (host->receivedData[4] == kRoomData) {
        // a guest's datagram through the relay: ENet's, from that guest's own (virtual) address
        CoopNet* n = it != interceptOwners().end() ? it->second : nullptr;
        if (!n || !n->mRoom.wanted || !n->mRoom.relayKnown || host->receivedDataLength <= kRoomDataHeader ||
            host->receivedAddress.host != n->mRoom.relay.host || host->receivedAddress.port != n->mRoom.relay.port)
            return 1;
        const u8* d = host->receivedData;
        host->receivedAddress = relayGuestAddress(static_cast<u16>(d[5] << 8 | d[6]));
        host->receivedData += kRoomDataHeader;
        host->receivedDataLength -= kRoomDataHeader;
        return 0;
    }
    if (it != interceptOwners().end()) {
        CoopNet::RoomAddr from;
        from.host = host->receivedAddress.host, from.port = host->receivedAddress.port;
        it->second->roomMessage(from, host->receivedData, host->receivedDataLength);
    }
    return 1;  // never ENet's
}

void CoopNet::rawSend(const RoomAddr& to, const std::vector<u8>& bytes) {
    if (!mHost) return;
    ENetBuffer buf;
    buf.data = const_cast<u8*>(bytes.data());
    buf.dataLength = bytes.size();
    const ENetAddress a = toEnet(to);
    enet_socket_send(mHost->socket, &a, &buf, 1);
}

void CoopNet::startJoinRoom(const std::string& code) {
    shutdown("");
    if (!enetReady()) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Online play couldn't start. Restart the game and try again.";
        return;
    }
    mHost = enet_host_create(nullptr, 1, static_cast<size_t>(CoopChannel::Count), 0, 0);
    if (!mHost) {
        mMode = CoopStatus::Mode::Failed, mMessage = "Couldn't connect. Check your internet and try again.";
        return;
    }
    mHost->mtu = kCoopMtu;
    mHost->intercept = &CoopNet::intercept;
    mRoom.joining = true, mRoom.startNs = nowNs();
    for (char c : code) mRoom.code += static_cast<char>(std::toupper(static_cast<unsigned char>(c)));
    mRoom.nonce = static_cast<u32>(std::random_device{}());
    mLocal.present = true, mLocal.name = name();
    mMode = CoopStatus::Mode::Joining;
    mMessage = "Finding room " + mRoom.code + "...";
    mJoinStartNs = nowNs();
    say("[coop] %s\n", mMessage.c_str());
}

void CoopNet::roomMessage(const RoomAddr& from, const u8* d, std::size_t n) {
    const u8 type = d[4];
    const bool fromRelay = mRoom.relayKnown && from.host == mRoom.relay.host && from.port == mRoom.relay.port;
    if (type == kRoomCode && mRoom.hosting && fromRelay && n >= 11) {
        // a newer room server adds an 8-byte owner secret after the code; an older one doesn't (then none is sent)
        mRoom.hasSecret = n >= 19;
        if (mRoom.hasSecret) std::memcpy(mRoom.secret, d + 11, 8);
        const std::string code(reinterpret_cast<const char*>(d + 5), 6);
        if (code != mRoom.code) {
            mRoom.code = code;
            mMessage = "Hosting, room code " + code;
            say("[coop] room code %s (relay %s)\n", code.c_str(), relayAt(mRelayAddr, mRoom.relayIx).c_str());
            publish();
        }
    } else if (type == kRoomGuest && mRoom.hosting && fromRelay && n >= 14) {
        // someone joining by code: open this side's NAT to them when a direct connection can work
        // (otherwise their traffic comes through the relay, tagged with their id)
        RoomPair p;
        p.guest = addressOf(d + 5, rd16(d + 9));
        p.guestId = rd16(d + 11);
        const bool direct = (d[13] & kRoomTryDirect) != 0;
        p.punches = direct ? 10 : 0, p.nextPunchNs = nowNs();
        p.untilNs = nowNs() + 30ull * 60 * 1000000000ull;
        auto same = std::find_if(mRoom.pairs.begin(), mRoom.pairs.end(), [&](const RoomPair& q) { return q.guestId == p.guestId; });
        if (same != mRoom.pairs.end()) *same = p;
        else if (mRoom.pairs.size() < 64) mRoom.pairs.push_back(p);
        say("[coop] join attempt by room code: guest #%u from %s:%u%s\n", p.guestId, ipText(p.guest).c_str(), p.guest.port,
            direct ? "" : " (through the room server)");
    } else if ((type == kRoomJoinOk || type == kRoomJoinFail) && mRoom.joining && !mRoom.gotHost && fromRelay && n >= 10 && rd32(d + 5) == mRoom.nonce) {
        if (type == kRoomJoinFail) {
            if (d[9] == 1) mRoom.notFound = true;
            if (d[9] == 1 && nextRelay("doesn't have this room")) return;
            say("[coop] room %s: failed at %s\n", mRoom.code.c_str(), relayAt(mRelayAddr, mRoom.relayIx).c_str());
            shutdown(d[9] == 1 ? "Room code not found: check the code with your friend" : "Too many people are playing right now. Try again in a moment.");
            mMode = CoopStatus::Mode::Failed;
            say("[coop] %s\n", mMessage.c_str());
            return;
        }
        if (n < 18) return;
        mRoom.gotHost = true;
        mRoom.host = addressOf(d + 9, rd16(d + 13));
        mRoom.guestId = rd16(d + 15);
        const std::string ip = ipText(mRoom.host);
        if (mForceRelay || !(d[17] & kRoomTryDirect)) {
            // straight through the relay: --force-relay (testing), or no real address to try
            say("[coop] room %s: the host is %s:%u; %s\n", mRoom.code.c_str(), ip.c_str(), mRoom.host.port,
                mForceRelay ? "through the relay only (--force-relay)" : "no direct route (a tunnel), through the room server");
            connectViaRelay();
        } else {
            // hole punching: probes to the host (its NAT opens to us as ours does to it), and
            // ENet's connection straight to it; the relay if that hasn't worked in 2 seconds
            mRoom.punches = 10, mRoom.nextPunchNs = nowNs();
            mRoom.directUntilNs = nowNs() + 2000000000ull;
            const ENetAddress h = toEnet(mRoom.host);
            mServer = enet_host_connect(mHost, &h, static_cast<size_t>(CoopChannel::Count), kCoopProtocol);
            mMessage = "Joining room " + mRoom.code + "...";
            say("[coop] room %s: the host is %s:%u, connecting directly\n", mRoom.code.c_str(), ip.c_str(), mRoom.host.port);
        }
    }
    // kRoomPunch: only opens the NAT; nothing to do
}

// The next room server in the list, if there is one (a room lives on one: see roomMessage).
bool CoopNet::nextRelay(const char* why) {
    const std::string next = relayAt(mRelayAddr, mRoom.relayIx + 1);
    if (next.empty()) return false;
    say("[coop] room server %s %s, trying %s\n", relayAt(mRelayAddr, mRoom.relayIx).c_str(), why, next.c_str());
    mRoom.relayIx++, mRoom.relayKnown = false, mRoom.startNs = nowNs(), mRoom.nextSendNs = 0;
    return true;
}

void CoopNet::roomTick() {
    if (!mHost || (!mRoom.hosting && !mRoom.joining)) return;
    const u64 now = nowNs();
    const std::string relayName = relayAt(mRelayAddr, mRoom.relayIx);
    if (!mRoom.relayKnown) {
        ENetAddress ra{};
        if (!resolveHostPort(relayName, 27016, ra)) {
            if (nextRelay("can't be found")) return;
            if (mRoom.joining) shutdown(mRoom.notFound ? "Room code not found: check the code with your friend" : "Couldn't connect. Check your internet and try again."), mMode = CoopStatus::Mode::Failed;
            else mMessage = "Hosting, but couldn't get a room code.", mRoom.hosting = false;
            say("[coop] can't find the room server %s\n", relayName.c_str());
            return;
        }
        mRoom.relay.host = ra.host, mRoom.relay.port = ra.port;
        mRoom.relayKnown = true;
        interceptOwners()[mHost] = this;
    }
    if (mRoom.hosting) {
        // a code (asked twice a second until the relay answers), then a heartbeat every 2 seconds
        if (now >= mRoom.nextSendNs) {
            if (mRoom.code.empty()) {
                if (now - mRoom.startNs > 6000000000ull && nextRelay("didn't answer")) return;
                std::vector<u8> reg = roomMsg(kRoomRegister);
                reg.push_back(1);  // (says this host can keep an owner secret: an older room server ignores it)
                rawSend(mRoom.relay, reg);
                mRoom.nextSendNs = now + (now - mRoom.startNs > 6000000000ull ? 2000000000ull : 500000000ull);
                const std::string noCode = "Hosting, but couldn't get a room code.";
                if (now - mRoom.startNs > 6000000000ull && mMessage != noCode) mMessage = noCode, say("[coop] no answer from the room server (%s)\n", relayName.c_str()), publish();
            } else {
                std::vector<u8> m = roomMsg(kRoomHeartbeat);
                m.insert(m.end(), mRoom.code.begin(), mRoom.code.end());
                // the room's summary for the relay's public list: flags (1 public, 2 full),
                // players, the limit, the host's scenario, name and stage
                int players = 1;
                for (const CoopRemote& r : mRemotes) players += r.info.present && r.info.id != mLocalId ? 1 : 0;
                m.push_back(static_cast<u8>((mPublic ? 1 : 0) | (players >= mMaxPlayers ? 2 : 0)));
                m.push_back(static_cast<u8>(players)), m.push_back(static_cast<u8>(mMaxPlayers));
                m.push_back(static_cast<u8>(std::clamp<s32>(mLocal.scenario, 0, 255)));
                const auto text = [&m](const std::string& t, std::size_t most) {
                    const std::size_t n = std::min(t.size(), most);
                    m.push_back(static_cast<u8>(n));
                    m.insert(m.end(), t.begin(), t.begin() + static_cast<std::ptrdiff_t>(n));
                };
                text(mLocal.name, 23), text(mLocal.galaxy, 47);
                if (mRoom.hasSecret) m.insert(m.end(), mRoom.secret, mRoom.secret + 8);
                text(mLocal.mods, 63);  // the host's mods, for the list (after the secret: an older room server ignores it)
                rawSend(mRoom.relay, m);
                mRoom.nextSendNs = now + 2000000000ull;
            }
        }
        for (RoomPair& p : mRoom.pairs) {
            if (p.punches > 0 && now >= p.nextPunchNs) {
                std::vector<u8> m = roomMsg(kRoomPunch);
                be32(m, 0);
                rawSend(p.guest, m);
                p.punches--, p.nextPunchNs = now + 100000000ull;
            }
        }
        std::erase_if(mRoom.pairs, [now](const RoomPair& p) { return now > p.untilNs; });
        return;
    }
    // joining by code
    if (!mRoom.gotHost) {
        if (now - mRoom.startNs > 6000000000ull) {
            if (nextRelay("didn't answer")) return;
            say("[coop] room %s: failed at %s\n", mRoom.code.c_str(), relayName.c_str());
            shutdown(mRoom.notFound ? "Room code not found: check the code with your friend" : "Couldn't connect. Check your internet and try again.");
            mMode = CoopStatus::Mode::Failed;
            say("[coop] %s\n", mMessage.c_str());
            return;
        }
        if (now >= mRoom.nextSendNs) {
            std::vector<u8> m = roomMsg(kRoomJoin);
            m.insert(m.end(), mRoom.code.begin(), mRoom.code.end());
            be32(m, mRoom.nonce);
            rawSend(mRoom.relay, m);
            mRoom.nextSendNs = now + 500000000ull;
        }
        return;
    }
    if (mRoom.punches > 0 && now >= mRoom.nextPunchNs) {
        std::vector<u8> m = roomMsg(kRoomPunch);
        be32(m, mRoom.nonce);
        rawSend(mRoom.host, m);
        mRoom.punches--, mRoom.nextPunchNs = now + 100000000ull;
    }
    // no direct connection in time (or --force-relay): through the relay's port for this player
    const bool connected = mServer && mServer->state == ENET_PEER_STATE_CONNECTED;
    if (mMode == CoopStatus::Mode::Joining && !mRoom.viaRelay && !connected && now >= mRoom.directUntilNs && mRoom.gotHost) {
        say("[coop] room %s: no direct connection in 2 s\n", mRoom.code.c_str());
        connectViaRelay();
    }
}

// ENet's connection to the host through the relay's one port: ENet's datagrams go to the relay
// unchanged, and come back from it (the relay knows this player by the address it sees).
void CoopNet::connectViaRelay() {
    if (mServer) enet_peer_reset(mServer);
    const ENetAddress r = toEnet(mRoom.relay);
    mServer = enet_host_connect(mHost, &r, static_cast<size_t>(CoopChannel::Count), kCoopProtocol);
    if (!mServer) {
        shutdown("Couldn't connect. Check your internet and try again."), mMode = CoopStatus::Mode::Failed;
        return;
    }
    mRoom.viaRelay = true;
    mMessage = "Joining room " + mRoom.code + "...";
    say("[coop] room %s: connecting through the room server (%s)\n", mRoom.code.c_str(), relayAt(mRelayAddr, mRoom.relayIx).c_str());
    publish();
}

// ---- The relay's public rooms (Join Co-op) ----------------------------------------------------
// 10 LIST_REQUEST {nonce} to the relay; 11 LIST {nonce, public rooms in all, count, then count
// entries: code[6], flags (1 public, 2 full), players, the limit, scenario, name, stage (a length
// byte and text each)}. tools/coop_relay/README.md has the protocol.

// Every server in the list is asked, each with its own nonce on the one socket, and the rooms of
// those that answered within 5 s are merged (a duplicate code is shown once).
struct RoomBrowser::Impl {
    struct Server {
        std::string text;
        ENetAddress addr{};
        bool known = false;
        u32 nonce = 0;
        u64 answerNs = 0;
        std::vector<PublicRoom> rooms;
    };
    ENetSocket sock = ENET_SOCKET_NULL;
    std::string list;  // the room-server list as given; servers has one entry per item
    std::vector<Server> servers;
    u64 askedNs = 0, firstAskNs = 0;
    bool stale = false;  // rooms need rebuilding from the servers
};

RoomBrowser::RoomBrowser() : mImpl(std::make_unique<Impl>()) {}

RoomBrowser::~RoomBrowser() {
    if (mImpl->sock != ENET_SOCKET_NULL) enet_socket_destroy(mImpl->sock);
}

void RoomBrowser::refresh(const std::string& relayHostPort) {
    Impl& m = *mImpl;
    const u64 now = nowNs();
    if (m.askedNs && now - m.askedNs < 1000000000ull) return;
    if (!enetReady()) return;
    if (relayHostPort != m.list || m.servers.empty()) {
        m.list = relayHostPort, m.servers.clear();
        for (int i = 0; !relayAt(m.list, i).empty(); i++) {
            Impl::Server s;
            s.text = relayAt(m.list, i);
            s.known = resolveHostPort(s.text, 27016, s.addr);
            m.servers.push_back(std::move(s));
        }
        m.stale = true;
    }
    if (m.sock == ENET_SOCKET_NULL) {
        m.sock = enet_socket_create(ENET_SOCKET_TYPE_DATAGRAM);
        if (m.sock == ENET_SOCKET_NULL) return;
        enet_socket_set_option(m.sock, ENET_SOCKOPT_NONBLOCK, 1);
    }
    for (Impl::Server& s : m.servers) {
        if (!s.known) continue;
        s.nonce = static_cast<u32>(std::random_device{}());
        std::vector<u8> msg = roomMsg(10);
        be32(msg, s.nonce);
        msg.resize(256, 0);  // (padded: the room server answers a short request with a short list, so this can't be used to flood others)
        ENetBuffer buf;
        buf.data = msg.data(), buf.dataLength = msg.size();
        enet_socket_send(m.sock, &s.addr, &buf, 1);
    }
    m.askedNs = now;
    if (!m.firstAskNs) m.firstAskNs = now;
}

void RoomBrowser::poll() {
    Impl& m = *mImpl;
    if (m.sock == ENET_SOCKET_NULL) return;
    u8 data[2048];
    for (int guard = 0; guard < 16; guard++) {
        ENetAddress from{};
        ENetBuffer buf;
        buf.data = data, buf.dataLength = sizeof data;
        const int n = enet_socket_receive(m.sock, &from, &buf, 1);
        if (n <= 0) break;
        if (n < 11 || std::memcmp(data, "G2CR", 4) != 0 || data[4] != 11) continue;
        Impl::Server* srv = nullptr;
        for (Impl::Server& s : m.servers)
            if (s.known && from.host == s.addr.host && from.port == s.addr.port) srv = &s;
        if (!srv || rd32(data + 5) != srv->nonce) continue;  // not a listed server, or an older request's answer
        std::vector<PublicRoom> rooms;
        std::size_t at = 11;
        const auto text = [&](std::string& out) {
            if (at >= static_cast<std::size_t>(n)) return false;
            const std::size_t len = data[at++];
            if (len > static_cast<std::size_t>(n) - at) return false;
            out.assign(reinterpret_cast<const char*>(data + at), len);
            for (char& c : out)
                if (static_cast<unsigned char>(c) < 0x20 || static_cast<unsigned char>(c) > 0x7E) c = '?';
            at += len;
            return true;
        };
        for (int i = 0; i < data[10]; i++) {
            if (at + 10 > static_cast<std::size_t>(n)) break;
            PublicRoom r;
            r.code.assign(reinterpret_cast<const char*>(data + at), 6);
            r.full = (data[at + 6] & 2) != 0, r.players = data[at + 7], r.maxPlayers = data[at + 8], r.scenario = data[at + 9];
            at += 10;
            if (!text(r.host) || !text(r.stage) || !CoopNet::isRoomCode(r.code)) break;
            rooms.push_back(std::move(r));
        }
        // then, from a newer room server, each listed room's host mods (an older one sends none)
        for (PublicRoom& r : rooms)
            if (!text(r.mods)) break;
        srv->rooms = std::move(rooms), srv->answerNs = nowNs(), mAnswered = true, m.stale = true;
    }
    // the rooms of every server that answered lately; a server gone silent drops out
    const u64 now = nowNs();
    bool dropped = false;
    for (const Impl::Server& s : m.servers)
        if (!s.answerNs || now - s.answerNs > 5000000000ull) dropped |= !s.rooms.empty();
    if (!m.stale && !dropped) return;
    m.stale = false;
    std::vector<PublicRoom> merged;
    for (Impl::Server& s : m.servers) {
        if (!s.answerNs || now - s.answerNs > 5000000000ull) {
            s.rooms.clear();
            continue;
        }
        for (const PublicRoom& r : s.rooms)
            if (std::none_of(merged.begin(), merged.end(), [&](const PublicRoom& o) { return o.code == r.code; })) merged.push_back(r);
    }
    mRooms = std::move(merged);
}

std::string RoomBrowser::problem() const {
    const Impl& m = *mImpl;
    if (!m.servers.empty() && std::none_of(m.servers.begin(), m.servers.end(), [](const Impl::Server& s) { return s.known; }))
        return "Couldn't load public sessions. Check your internet.";
    if (!m.firstAskNs) return "";
    const u64 now = nowNs();
    u64 last = 0;  // the latest answer from any server
    for (const Impl::Server& s : m.servers) last = std::max(last, s.answerNs);
    const u64 since = last ? last : m.firstAskNs;
    if (now - since > 5000000000ull) return "Couldn't load public sessions. Check your internet.";
    if (!mAnswered) return "Looking for public sessions...";
    return "";
}

bool parseCoopArgs(int argc, char** argv, CoopLaunch& out, std::string& err) {
    auto isValue = [&](int i) { return i < argc && argv[i][0] != '-'; };
    for (int i = 1; i < argc; i++) {
        const std::string a = argv[i];
        if (a == "--host") {
            out.mode = CoopLaunch::Mode::Host;
            if (isValue(i + 1)) {
                const int port = std::atoi(argv[++i]);
                if (port <= 0 || port > 65535) return err = "--host: bad port " + std::string(argv[i]), false;
                out.port = port;
            }
        } else if (a == "--room") {
            // hosting: with a room code; with a code: join that room
            if (isValue(i + 1)) {
                const std::string code = argv[++i];
                if (!CoopNet::isRoomCode(code)) return err = "--room: not a room code: " + code, false;
                out.mode = CoopLaunch::Mode::Join, out.address = code;
            } else {
                out.room = true;
            }
        } else if (a == "--relay") {
            if (!isValue(i + 1)) return err = "--relay needs <host>:<port>", false;
            out.relay = argv[++i];
        } else if (a == "--room-server") {
            out.roomServerPort = isValue(i + 1) ? std::clamp(std::atoi(argv[++i]), 1, 65535) : 27016;
        } else if (a == "--force-relay") {
            out.forceRelay = true;
        } else if (a == "--public") {
            out.publicRoom = out.room = true;
        } else if (a == "--join-public") {
            out.joinPublic = true;
        } else if (a == "--join") {
            if (!isValue(i + 1)) return err = "--join needs <ip>:<port> or a room code", false;
            const std::string v = argv[++i];
            const CoopNet::JoinTarget t = CoopNet::parseJoinTarget(v);
            if (!t.ok) return err = "--join: enter a 6-letter Room Code or IP:port, not " + v, false;
            out.mode = CoopLaunch::Mode::Join;
            if (t.isCode) out.address = t.code;
            else out.address = t.host, out.port = t.port;
        } else if (a == "--name") {
            if (i + 1 >= argc) return err = "--name needs a name", false;
            out.name = argv[++i];
        } else if (a == "--max-players") {
            if (i + 1 >= argc) return err = "--max-players needs a number", false;
            out.maxPlayers = std::clamp(std::atoi(argv[++i]), 2, kCoopMaxPlayers);
        }
    }
    return true;
}

}  // namespace g2c
