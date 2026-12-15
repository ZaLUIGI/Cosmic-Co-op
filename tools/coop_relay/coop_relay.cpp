// Standalone UDP matchmaker / fallback relay for SMG-CosmicCoop. Everything goes through one UDP
// port: room codes, the public list, and the game traffic of players who can't connect directly.
// One port is what a UDP tunnel or a single forwarded port gives; behind such a tunnel
// every player arrives from 127.0.0.1 with a port of its own, so players are told apart only by
// their address and port, and no one is sent to connect directly to an address the relay saw.
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define _WINSOCK_DEPRECATED_NO_WARNINGS
#define _CRT_SECURE_NO_WARNINGS
#include <winsock2.h>
#include <ws2tcpip.h>
#ifndef SIO_UDP_CONNRESET
#define SIO_UDP_CONNRESET _WSAIOW(IOC_VENDOR, 12)
#endif
typedef SOCKET sock_t;
static const sock_t kBadSock = INVALID_SOCKET;
static void closeSock(sock_t s) { closesocket(s); }
static bool wouldBlock() { return WSAGetLastError() == WSAEWOULDBLOCK; }
static int pollSocks(struct pollfd* f, unsigned n, int ms) { return WSAPoll(f, (ULONG)n, ms); }
#else
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <unistd.h>
typedef int sock_t;
static const sock_t kBadSock = -1;
static void closeSock(sock_t s) { close(s); }
static bool wouldBlock() { return errno == EWOULDBLOCK || errno == EAGAIN; }
static int pollSocks(struct pollfd* f, unsigned n, int ms) { return poll(f, (nfds_t)n, ms); }
#endif

#include <chrono>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <algorithm>
#include <atomic>
#include <cstring>
#include <ctime>
#include <map>
#include <memory>
#include <random>
#include <string>
#include <thread>
#include <vector>

#ifdef COOP_RELAY_EMBED
#include "coop_net.hpp"  // roomServerStart / roomServerStop
#endif

namespace {

typedef std::chrono::steady_clock Clock;
typedef Clock::time_point TimePoint;

enum MsgType : uint8_t {
    MSG_HOST_REGISTER = 1, MSG_ROOM = 2, MSG_HOST_HEARTBEAT = 3, MSG_JOIN = 4,
    MSG_JOIN_OK = 5, MSG_JOIN_FAIL = 6, MSG_GUEST_COMING = 7, MSG_PUNCH = 8,
    MSG_LIST_REQUEST = 10, MSG_LIST = 11, MSG_DATA = 12
};
static const uint8_t kFlagTryDirect = 1;  // JOIN_OK / GUEST_COMING: both sides came with real addresses

static const char kMagic[4] = {'G', '2', 'C', 'R'};
static const char kAlphabet[] = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
static const size_t kMaxRooms = 4096;
static const size_t kMaxLinks = 4096;
static const size_t kMaxListed = 32;         // rooms in one LIST answer
static const size_t kMaxListBytes = 1200;    // and its size (one datagram, under common MTUs)
static const double kListInterval = 0.5;     // one LIST per asker per half second
static const size_t kMaxAskers = 65536;
static const size_t kMaxRoomsPerIp = 8;      // rooms one address can hold open (loopback, i.e. a tunnel or a test, is exempt)
static const size_t kMaxLinksPerIp = 64;     // and guest links
static const size_t kSecretLen = 8;          // a room's owner secret
static const size_t kListFullRequest = 256;  // a LIST_REQUEST this long (what current clients send) gets the whole list;
static const size_t kListShortBytes = 128;   // a shorter one (an older client) a list this size at most, so a spoofed one can't flood a victim
static const size_t kDataHeader = 7;         // "G2CR", MSG_DATA, guest id (u16)

struct Endpoint {
    uint32_t ip = 0;   // network byte order, as stored in sockaddr_in
    uint16_t port = 0; // host byte order
    bool valid = false;
    bool operator==(const Endpoint& o) const { return valid == o.valid && ip == o.ip && port == o.port; }
    bool loopback() const { return ((const unsigned char*)&ip)[0] == 127; }
    std::pair<uint32_t, uint16_t> key() const { return std::make_pair(ip, port); }
};

static Endpoint fromAddr(const sockaddr_in& a) {
    Endpoint e; e.ip = a.sin_addr.s_addr; e.port = ntohs(a.sin_port); e.valid = true; return e;
}
static sockaddr_in toAddr(const Endpoint& e) {
    sockaddr_in a; memset(&a, 0, sizeof(a));
    a.sin_family = AF_INET; a.sin_addr.s_addr = e.ip; a.sin_port = htons(e.port); return a;
}
static std::string epStr(const Endpoint& e) {
    char buf[64]; char ip[32] = "?"; in_addr ia; ia.s_addr = e.ip;
    inet_ntop(AF_INET, &ia, ip, sizeof(ip));
    snprintf(buf, sizeof(buf), "%s:%u", ip, (unsigned)e.port);
    return buf;
}

struct Options {
    uint16_t port = 27016;
    std::string bindAddr = "0.0.0.0";
    bool verbose = false;
    double roomTimeout = 15.0;
    double pairTimeout = 30.0;   // a guest link with no traffic for this long is closed
};

static void logEvent(const char* fmt, ...) {
    char buf[512];
    va_list ap; va_start(ap, fmt); vsnprintf(buf, sizeof(buf), fmt, ap); va_end(ap);
#ifdef COOP_RELAY_EMBED
    printf("[relay] %s\n", buf);  // in the game: its log, no clock
#else
    time_t t = time(nullptr); tm lt;
#ifdef _WIN32
    localtime_s(&lt, &t);
#else
    localtime_r(&t, &lt);
#endif
    char ts[32]; strftime(ts, sizeof(ts), "%H:%M:%S", &lt);
    printf("[%s] %s\n", ts, buf);
#endif
    fflush(stdout);
}

static sock_t makeUdp(const std::string& bindAddr, uint16_t port) {
    sock_t s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    if (s == kBadSock) return kBadSock;
#ifdef _WIN32
    u_long nb = 1; ioctlsocket(s, FIONBIO, &nb);
    BOOL off = FALSE; DWORD ret = 0;
    WSAIoctl(s, SIO_UDP_CONNRESET, &off, sizeof(off), nullptr, 0, &ret, nullptr, nullptr);
#else
    fcntl(s, F_SETFL, fcntl(s, F_GETFL, 0) | O_NONBLOCK);
#endif
    sockaddr_in a; memset(&a, 0, sizeof(a));
    a.sin_family = AF_INET; a.sin_port = htons(port);
    if (inet_pton(AF_INET, bindAddr.c_str(), &a.sin_addr) != 1) { closeSock(s); return kBadSock; }
    if (bind(s, (sockaddr*)&a, sizeof(a)) != 0) { closeSock(s); return kBadSock; }
    return s;
}

// One joining player's link through the relay. The guest sends ENet's datagrams to the relay
// unchanged; they go on to the host as MSG_DATA {guest id, datagram}. The host answers with
// MSG_DATA {guest id, datagram}, which goes to the guest unchanged. (The host's datagrams for
// every guest leave from one address, so the id says which guest each is for.)
struct Link {
    uint16_t id = 0;
    std::string room;
    Endpoint guest;
    TimePoint last, made;
    bool flowing = false;                    // game traffic seen (logged once)
    uint64_t toHost = 0, toGuest = 0;        // bytes
};

struct Room {
    std::string code;
    Endpoint host;
    TimePoint last;
    TimePoint made;
    // what the host's heartbeat says about it (all empty for an old heartbeat: a private room)
    bool isPublic = false, full = false;
    uint8_t players = 0, maxPlayers = 0, scenario = 0;
    std::string name, stage;
    std::string mods;  // the host's mods ('|'-separated names), sent after the summary (and the secret)
    // set when the host registered with the secret marker (see HOST_REGISTER in the README); a room
    // without one (an older client's) is run as before
    bool hasSecret = false;
    unsigned char secret[kSecretLen] = {};
};

// A short text from a datagram: its length byte, then that many bytes, printable ASCII kept.
static bool readText(const unsigned char* d, size_t n, size_t& at, size_t max, std::string& out) {
    if (at >= n) return false;
    size_t len = d[at++];
    if (len > n - at) return false;
    out.clear();
    for (size_t i = 0; i < len && out.size() < max; ++i) {
        unsigned char c = d[at + i];
        out.push_back(c >= 0x20 && c <= 0x7E ? (char)c : '?');
    }
    at += len;
    return true;
}

struct Relay {
    Options opt;
    std::atomic<bool> stop{false};  // the embedded room server: set to end loop()
    sock_t sock = kBadSock;
    std::map<std::string, Room> rooms;
    std::map<std::pair<uint32_t, uint16_t>, TimePoint> askers;  // LIST_REQUEST rate limit (by address; loopback by address and port)
    std::map<uint16_t, Link> links;                              // by guest id
    std::map<std::pair<uint32_t, uint16_t>, uint16_t> byGuest;   // guest endpoint -> id
    uint16_t nextId = 1;
    std::mt19937 rng{std::random_device{}()};
    std::vector<unsigned char> buf = std::vector<unsigned char>(65536);
    std::vector<unsigned char> out = std::vector<unsigned char>(65536 + kDataHeader);
    uint64_t minuteBytes = 0;
    TimePoint lastStats = Clock::now();

    void sendTo(const Endpoint& to, const void* data, size_t len) {
        sockaddr_in a = toAddr(to);
        sendto(sock, (const char*)data, (int)len, 0, (sockaddr*)&a, sizeof(a));
    }

    static void put16(std::vector<unsigned char>& v, uint16_t x) { v.push_back((unsigned char)(x >> 8)); v.push_back((unsigned char)(x & 255)); }
    static void put32(std::vector<unsigned char>& v, uint32_t x) {
        v.push_back((unsigned char)(x >> 24)); v.push_back((unsigned char)((x >> 16) & 255));
        v.push_back((unsigned char)((x >> 8) & 255)); v.push_back((unsigned char)(x & 255));
    }
    static std::vector<unsigned char> header(uint8_t type) {
        std::vector<unsigned char> v(kMagic, kMagic + 4); v.push_back(type); return v;
    }
    static void putIp(std::vector<unsigned char>& v, uint32_t netIp) {
        const unsigned char* p = (const unsigned char*)&netIp; v.insert(v.end(), p, p + 4);
    }

    std::string makeCode() {
        for (int tries = 0; tries < 1000; ++tries) {
            std::string c;
            for (int i = 0; i < 6; ++i) c.push_back(kAlphabet[rng() % (sizeof(kAlphabet) - 1)]);
            if (!rooms.count(c)) return c;
        }
        return std::string();
    }

    size_t roomsOf(uint32_t ip) const {
        size_t c = 0;
        for (const auto& kv : rooms) c += kv.second.host.ip == ip;
        return c;
    }
    size_t linksOf(uint32_t ip) const {
        size_t c = 0;
        for (const auto& kv : links) c += kv.second.guest.ip == ip;
        return c;
    }
    // 8 random bytes from the system's random device (/dev/urandom, or rand_s on Windows)
    static void randomSecret(unsigned char* out) {
        std::random_device rd;
        for (size_t i = 0; i < kSecretLen; i += 4) {
            const uint32_t x = rd();
            for (size_t j = 0; j < 4; ++j) out[i + j] = (unsigned char)(x >> (j * 8));
        }
    }

    uint16_t newId() {
        for (int tries = 0; tries < 65535; ++tries) {
            uint16_t id = nextId++;
            if (nextId == 0) nextId = 1;
            if (id != 0 && !links.count(id)) return id;
        }
        return 0;
    }

    void closeLink(std::map<uint16_t, Link>::iterator it, const char* why) {
        const Link& l = it->second;
        logEvent("guest #%u left room %s (%s; relayed %.1f KB to the host, %.1f KB back)", (unsigned)l.id, l.room.c_str(), why,
                 l.toHost / 1024.0, l.toGuest / 1024.0);
        byGuest.erase(l.guest.key());
        links.erase(it);
    }

    void sendJoinInfo(const Room& r, const Link& l, uint32_t nonce) {
        // a direct connection is only worth trying when neither side came through a tunnel
        const uint8_t flags = (!r.host.loopback() && !l.guest.loopback()) ? kFlagTryDirect : 0;
        auto ok = header(MSG_JOIN_OK);
        put32(ok, nonce); putIp(ok, r.host.ip); put16(ok, r.host.port); put16(ok, l.id); ok.push_back(flags);
        sendTo(l.guest, ok.data(), ok.size());
        auto gc = header(MSG_GUEST_COMING);
        putIp(gc, l.guest.ip); put16(gc, l.guest.port); put16(gc, l.id); gc.push_back(flags);
        sendTo(r.host, gc.data(), gc.size());
    }

    void handle(const unsigned char* d, size_t n, const Endpoint& src) {
        auto now = Clock::now();
        if (n < 5 || memcmp(d, kMagic, 4) != 0) {
            // a guest's game traffic: on to its host, with its id
            auto g = byGuest.find(src.key());
            if (g == byGuest.end()) return;
            auto li = links.find(g->second);
            if (li == links.end()) return;
            Link& l = li->second;
            auto ri = rooms.find(l.room);
            if (ri == rooms.end()) return;
            memcpy(out.data(), kMagic, 4); out[4] = MSG_DATA;
            out[5] = (unsigned char)(l.id >> 8); out[6] = (unsigned char)(l.id & 255);
            memcpy(out.data() + kDataHeader, d, n);
            sendTo(ri->second.host, out.data(), n + kDataHeader);
            l.last = now, l.toHost += n, minuteBytes += n;
            if (!l.flowing) {
                l.flowing = true;
                logEvent("guest #%u <-> host of room %s: game traffic through the relay", (unsigned)l.id, l.room.c_str());
            }
            return;
        }
        uint8_t type = d[4];
        if (type == MSG_DATA) {
            // the host's game traffic for one guest
            if (n < kDataHeader) return;
            const uint16_t id = (uint16_t)(d[5] << 8 | d[6]);
            auto li = links.find(id);
            if (li == links.end()) return;
            Link& l = li->second;
            auto ri = rooms.find(l.room);
            if (ri == rooms.end() || !(ri->second.host == src)) return;
            sendTo(l.guest, d + kDataHeader, n - kDataHeader);
            l.last = now, l.toGuest += n - kDataHeader, minuteBytes += n - kDataHeader;
        } else if (type == MSG_HOST_REGISTER) {
            for (auto& kv : rooms) {
                if (kv.second.host == src) {
                    kv.second.last = now;
                    auto r = header(MSG_ROOM); r.insert(r.end(), kv.first.begin(), kv.first.end());
                    if (kv.second.hasSecret) r.insert(r.end(), kv.second.secret, kv.second.secret + kSecretLen);
                    sendTo(src, r.data(), r.size());
                    return;
                }
            }
            if (rooms.size() >= kMaxRooms) return;
            if (!src.loopback() && roomsOf(src.ip) >= kMaxRoomsPerIp) return;
            std::string code = makeCode();
            if (code.empty()) return;
            Room room; room.code = code; room.host = src; room.last = now; room.made = now;
            // a host that says it can keep a secret (one extra byte, 1) gets one; an older host's room has none
            room.hasSecret = n >= 6 && d[5] == 1;
            if (room.hasSecret) randomSecret(room.secret);
            rooms[code] = room;
            auto r = header(MSG_ROOM); r.insert(r.end(), code.begin(), code.end());
            if (room.hasSecret) r.insert(r.end(), room.secret, room.secret + kSecretLen);
            sendTo(src, r.data(), r.size());
            logEvent("room %s opened by %s (%zu room%s now)%s", code.c_str(), epStr(src).c_str(), rooms.size(), rooms.size() == 1 ? "" : "s",
                     room.hasSecret ? ", owner secret" : ", no owner secret (older host)");
        } else if (type == MSG_HOST_HEARTBEAT) {
            if (n < 11) return;
            auto it = rooms.find(std::string((const char*)d + 5, 6));
            if (it == rooms.end()) return;
            Room& room = it->second;
            // the summary after the code: flags (1 public, 2 full), players, max players,
            // scenario, the host's name and stage (each a length byte and text); then, for a room that
            // has one, the owner secret. Without the right secret the heartbeat is ignored.
            size_t at = 15;
            std::string name, stage;
            const bool summary = n >= 15 && readText(d, n, at, 23, name) && readText(d, n, at, 47, stage);
            if (room.hasSecret) {
                if (!summary || n - at < kSecretLen) return;
                unsigned char diff = 0;
                for (size_t i = 0; i < kSecretLen; ++i) diff |= (unsigned char)(d[at + i] ^ room.secret[i]);
                if (diff) return;
            }
            // a newer host's mods, after the summary and the secret (an older host sends none)
            if (summary) {
                size_t a3 = at + (room.hasSecret ? kSecretLen : 0);
                std::string mods;
                room.mods = readText(d, n, a3, 63, mods) ? mods : std::string();
            }
            room.last = now;
            if (!(room.host == src)) {
                logEvent("room %s: its host now comes from %s", it->first.c_str(), epStr(src).c_str());
                room.host = src;
            }
            if (n >= 15) {
                const bool wasPublic = room.isPublic;
                room.isPublic = (d[11] & 1) != 0, room.full = (d[11] & 2) != 0;
                room.players = d[12], room.maxPlayers = d[13], room.scenario = d[14];
                size_t a2 = 15;
                if (readText(d, n, a2, 23, name)) room.name = name;
                if (readText(d, n, a2, 47, stage)) room.stage = stage;
                if (room.isPublic != wasPublic)
                    logEvent("room %s is %s (host \"%s\")", room.code.c_str(), room.isPublic ? "public" : "private", room.name.c_str());
            }
        } else if (type == MSG_JOIN) {
            if (n < 15) return;
            std::string code((const char*)d + 5, 6);
            uint32_t nonce = ((uint32_t)d[11] << 24) | ((uint32_t)d[12] << 16) | ((uint32_t)d[13] << 8) | d[14];
            auto it = rooms.find(code);
            auto fail = [&](uint8_t reason) {
                auto f = header(MSG_JOIN_FAIL); put32(f, nonce); f.push_back(reason);
                sendTo(src, f.data(), f.size());
                logEvent("join refused: %s from %s (%s)", code.c_str(), epStr(src).c_str(), reason == 1 ? "no such room" : "relay full");
            };
            if (it == rooms.end()) { fail(1); return; }
            Room& room = it->second;
            auto g = byGuest.find(src.key());
            if (g != byGuest.end()) {
                auto li = links.find(g->second);
                if (li != links.end() && li->second.room == code) {  // asked again (a lost answer)
                    li->second.last = now;
                    sendJoinInfo(room, li->second, nonce);
                    return;
                }
                if (li != links.end()) closeLink(li, "joined another room");
            }
            const uint16_t id = links.size() < kMaxLinks && (src.loopback() || linksOf(src.ip) < kMaxLinksPerIp) ? newId() : 0;
            if (!id) { fail(2); return; }
            Link l; l.id = id; l.room = code; l.guest = src; l.last = now; l.made = now;
            links[id] = l;
            byGuest[src.key()] = id;
            sendJoinInfo(room, l, nonce);
            logEvent("guest #%u joining room %s from %s (host %s)%s", (unsigned)id, code.c_str(), epStr(src).c_str(), epStr(room.host).c_str(),
                     (!room.host.loopback() && !src.loopback()) ? "" : ", through the relay");
        } else if (type == MSG_LIST_REQUEST) {
            if (n < 9) return;
            // at most one answer per asker per kListInterval: an asker is an address (not address and port,
            // which one machine can vary at will); behind a tunnel or on one PC (loopback) it is address and port
            auto key = std::make_pair(src.ip, src.loopback() ? src.port : (uint16_t)0);
            auto a = askers.find(key);
            if (a != askers.end() && std::chrono::duration<double>(now - a->second).count() < kListInterval) return;
            if (a == askers.end() && askers.size() >= kMaxAskers) return;
            askers[key] = now;
            // the public rooms, those with room for more first, then the oldest
            std::vector<const Room*> pub;
            for (auto& kv : rooms)
                if (kv.second.isPublic) pub.push_back(&kv.second);
            std::sort(pub.begin(), pub.end(), [](const Room* x, const Room* y) {
                if (x->full != y->full) return !x->full;
                return x->made < y->made;
            });
            // a short request (an older client's) gets a short answer, a padded one the whole list
            const size_t maxBytes = n >= kListFullRequest ? kMaxListBytes : kListShortBytes;
            auto o = header(MSG_LIST);
            o.insert(o.end(), d + 5, d + 9);  // the asker's nonce
            o.push_back((unsigned char)std::min<size_t>(pub.size(), 255));
            const size_t countAt = o.size();
            o.push_back(0);
            unsigned char count = 0;
            // a whole-list answer ends with each listed room's host mods, in order (an older
            // client stops reading after the rooms)
            const bool withMods = n >= kListFullRequest;
            std::vector<unsigned char> modsTail;
            for (const Room* r : pub) {
                std::vector<unsigned char> e(r->code.begin(), r->code.end());
                e.push_back((unsigned char)((r->isPublic ? 1 : 0) | (r->full ? 2 : 0)));
                e.push_back(r->players), e.push_back(r->maxPlayers), e.push_back(r->scenario);
                e.push_back((unsigned char)r->name.size()), e.insert(e.end(), r->name.begin(), r->name.end());
                e.push_back((unsigned char)r->stage.size()), e.insert(e.end(), r->stage.begin(), r->stage.end());
                const size_t tail = withMods ? 1 + r->mods.size() : 0;
                if (count >= kMaxListed || o.size() + e.size() + modsTail.size() + tail > maxBytes) break;
                o.insert(o.end(), e.begin(), e.end());
                if (withMods) modsTail.push_back((unsigned char)r->mods.size()), modsTail.insert(modsTail.end(), r->mods.begin(), r->mods.end());
                ++count;
            }
            o.insert(o.end(), modsTail.begin(), modsTail.end());
            o[countAt] = count;
            sendTo(src, o.data(), o.size());
            if (opt.verbose) logEvent("list to %s: %u of %u public rooms", epStr(src).c_str(), (unsigned)count, (unsigned)pub.size());
        }
        // PUNCH and anything else: ignored
    }

    void housekeeping() {
        auto now = Clock::now();
        for (auto it = rooms.begin(); it != rooms.end();) {
            double age = std::chrono::duration<double>(now - it->second.last).count();
            if (age > opt.roomTimeout) {
                std::string code = it->first;
                for (auto li = links.begin(); li != links.end();) {
                    if (li->second.room == code) { auto cur = li++; closeLink(cur, "room closed"); }
                    else ++li;
                }
                it = rooms.erase(it);
                logEvent("room %s closed (no word from its host for %.0f s; %zu room%s left)", code.c_str(), opt.roomTimeout, rooms.size(),
                         rooms.size() == 1 ? "" : "s");
            } else ++it;
        }
        for (auto li = links.begin(); li != links.end();) {
            double age = std::chrono::duration<double>(now - li->second.last).count();
            if (age > opt.pairTimeout) {
                auto cur = li++;
                closeLink(cur, cur->second.flowing ? "no traffic" : "connected directly, or never came");
            } else ++li;
        }
        for (auto ait = askers.begin(); ait != askers.end();) {
            if (std::chrono::duration<double>(now - ait->second).count() > 10.0) ait = askers.erase(ait);
            else ++ait;
        }
        if (std::chrono::duration<double>(now - lastStats).count() >= 60.0) {
            if (!rooms.empty() || minuteBytes) {
                size_t pub = 0;
                for (auto& kv : rooms) pub += kv.second.isPublic;
                logEvent("status: %zu room%s (%zu public), %zu guest link%s, %.1f KB relayed in the last minute", rooms.size(),
                         rooms.size() == 1 ? "" : "s", pub, links.size(), links.size() == 1 ? "" : "s", minuteBytes / 1024.0);
            }
            minuteBytes = 0, lastStats = now;
        }
    }

    bool open() {
        sock = makeUdp(opt.bindAddr, opt.port);
        if (sock == kBadSock) {
#ifndef COOP_RELAY_EMBED
            fprintf(stderr, "cannot bind UDP %s:%u (in use?)\n", opt.bindAddr.c_str(), (unsigned)opt.port);
#endif
            return false;
        }
        logEvent("coop_relay listening on UDP %s:%u (one port for everything), room timeout %.0f s", opt.bindAddr.c_str(), (unsigned)opt.port,
                 opt.roomTimeout);
        return true;
    }

    void loop() {
        while (!stop) {
            pollfd m; m.fd = sock; m.events = POLLIN; m.revents = 0;
            int r = pollSocks(&m, 1, 100);
            if (r > 0 && (m.revents & POLLIN)) {
                for (int i = 0; i < 512; ++i) {
                    sockaddr_in a; socklen_t al = sizeof(a);
                    int got = (int)recvfrom(sock, (char*)buf.data(), (int)buf.size(), 0, (sockaddr*)&a, &al);
                    if (got < 0) { if (wouldBlock()) break; continue; }
                    handle(buf.data(), (size_t)got, fromAddr(a));
                }
            } else if (r < 0) {
#ifdef _WIN32
                Sleep(10);
#else
                usleep(10000);
#endif
            }
            housekeeping();
        }
        closeSock(sock), sock = kBadSock;
    }

    int run() {
        if (!open()) return 1;
        loop();
        return 0;
    }
};

}  // namespace

#ifndef COOP_RELAY_EMBED
int main(int argc, char** argv) {
    Relay relay;
    Options& o = relay.opt;
    for (int i = 1; i < argc; ++i) {
        std::string a = argv[i];
        auto next = [&]() -> const char* { return (i + 1 < argc) ? argv[++i] : ""; };
        if (a == "--port") o.port = (uint16_t)atoi(next());
        else if (a == "--bind") o.bindAddr = next();
        else if (a == "--pair-ports") { next(); printf("(--pair-ports is no longer used: everything goes through --port)\n"); }
        else if (a == "--room-timeout") o.roomTimeout = atof(next());
        else if (a == "--pair-timeout") o.pairTimeout = atof(next());
        else if (a == "--verbose") o.verbose = true;
        else {
            printf("usage: coop_relay [--port 27016] [--bind 0.0.0.0] [--room-timeout SEC] [--pair-timeout SEC] [--verbose]\n");
            return a == "--help" ? 0 : 1;
        }
    }
#ifdef _WIN32
    WSADATA wsa;
    if (WSAStartup(MAKEWORD(2, 2), &wsa) != 0) { fprintf(stderr, "WSAStartup failed\n"); return 1; }
#endif
    return relay.run();
}
#else
namespace g2c {
static std::unique_ptr<Relay> gRelay;
static std::thread gRelayThread;
bool roomServerStart(int port) {
    if (gRelay) return true;
#ifdef _WIN32
    WSADATA w;
    WSAStartup(MAKEWORD(2, 2), &w);
#endif
    auto r = std::make_unique<Relay>();
    r->opt.port = (uint16_t)port;
    if (!r->open()) {
        logEvent("can't listen on UDP %d (in use: another copy is already the room server)", port);
        return false;
    }
    gRelay = std::move(r);
    gRelayThread = std::thread([] { gRelay->loop(); });
    return true;
}
void roomServerStop() {
    if (!gRelay) return;
    gRelay->stop = true;
    gRelayThread.join();
    gRelay.reset();
}
}  // namespace g2c
#endif
