#include "wii_remote.hpp"

#include "critical.hpp"

#include <SDL3/SDL.h>

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <deque>
#include <map>

namespace g2c {
namespace {

using u8 = std::uint8_t;
using u16 = std::uint16_t;
using u32 = std::uint32_t;
using Clock = std::chrono::steady_clock;

constexpr u16 kVendor = 0x057E, kProductOld = 0x0306, kProductNew = 0x0330;  // RVL-CNT-01, RVL-CNT-01-TR
// Output reports (the first byte after the ID carries rumble in bit 0, always)
constexpr u8 kOutLeds = 0x11, kOutMode = 0x12, kOutIr1 = 0x13, kOutStatus = 0x15, kOutWrite = 0x16, kOutRead = 0x17, kOutIr2 = 0x1A;
// Input reports
constexpr u8 kInStatus = 0x20, kInRead = 0x21, kInAck = 0x22, kInData = 0x37;  // 0x37: buttons, accel, 10 IR bytes, 6 extension bytes
constexpr u32 kRegExtInit1 = 0xA400F0, kRegExtInit2 = 0xA400FB, kRegExtId = 0xA400FA, kRegExtCalib = 0xA40020;
constexpr u32 kRegMotionPlusId = 0xA600FA, kRegMotionPlusOn = 0xA600FE;
constexpr u32 kRegIrOn = 0xB00030, kRegIrBlock1 = 0xB00000, kRegIrBlock2 = 0xB0001A, kRegIrMode = 0xB00033;
constexpr u32 kEepromCalib = 0x0016;
constexpr float kCamW = 1023.0f, kCamH = 767.0f;
constexpr float kPi = 3.14159265f;

// ---------------------------------------------------------------- parsing (bytes in, values out)

struct AccCalib {
    float zero[3] = {512, 512, 512}, one[3] = {616, 616, 616};  // 10-bit readings at 0 g and at 1 g
    bool valid = false;
};
// 8 bytes: zero x y z (high 8 bits), their low 2 bits packed, then the same at 1 g
// (the remote's EEPROM 0x16; the Nunchuk's register 0x20).
AccCalib parseAccCalib(const u8* b) {
    AccCalib c;
    for (int i = 0; i < 3; i++) {
        c.zero[i] = static_cast<float>(b[i] << 2 | ((b[3] >> (4 - 2 * i)) & 3));
        c.one[i] = static_cast<float>(b[4 + i] << 2 | ((b[7] >> (4 - 2 * i)) & 3));
    }
    c.valid = true;
    for (int i = 0; i < 3; i++)
        if (std::fabs(c.one[i] - c.zero[i]) < 40 || c.zero[i] < 300 || c.zero[i] > 720) c.valid = false;  // (a blank or damaged block)
    if (!c.valid) c = AccCalib{};
    return c;
}

struct StickCalib {
    u8 max[2] = {0xE0, 0xE0}, min[2] = {0x20, 0x20}, centre[2] = {0x80, 0x80};
};
StickCalib parseStickCalib(const u8* b) {  // the Nunchuk's register 0x28: x max, min, centre; y max, min, centre
    StickCalib s;
    for (int i = 0; i < 2; i++) {
        const u8 mx = b[i * 3], mn = b[i * 3 + 1], ce = b[i * 3 + 2];
        if (mx > ce + 20 && ce > mn + 20) s.max[i] = mx, s.min[i] = mn, s.centre[i] = ce;
    }
    return s;
}
float stickAxis(u8 v, const StickCalib& s, int i) {
    const float d = static_cast<float>(v) - s.centre[i];
    const float span = d >= 0 ? static_cast<float>(s.max[i] - s.centre[i]) : static_cast<float>(s.centre[i] - s.min[i]);
    const float r = std::clamp(d / std::max(span, 1.0f), -1.0f, 1.0f);
    return std::fabs(r) < 0.08f ? 0.0f : r;  // (a worn stick rests a little off its centre)
}

// A reading in g along the remote's own axes (+x its left side, +y its back end, +z out of its
// face) as KPAD reports it to the game: (-x, -z, y). So a remote lying face up, pointing at the
// screen, reads (0, 0, 1) and gives (0, -1, 0); held straight up it reads (0, -1, 0) and gives
// (0, 0, -1). Those are the two poses the game's stick stand-ins (machine.cpp, KPADReadEx) report.
void toKpad(const float g[3], float out[3]) { out[0] = -g[0], out[1] = -g[2], out[2] = g[1]; }

struct Core {
    u32 buttons = 0;
    float g[3] = {0, 0, 1};
};
// The first 5 bytes of a data report: 2 of buttons (their bits are WPAD's own), 3 of acceleration,
// whose low bits sit in the buttons' spare bits.
Core parseCore(const u8* p, const AccCalib& c) {
    Core o;
    o.buttons = (p[0] | p[1] << 8) & 0x9F1Fu;
    const int raw[3] = {p[2] << 2 | ((p[0] >> 5) & 3), p[3] << 2 | ((p[1] >> 5) & 1) << 1, p[4] << 2 | ((p[1] >> 6) & 1) << 1};
    for (int i = 0; i < 3; i++) o.g[i] = (raw[i] - c.zero[i]) / (c.one[i] - c.zero[i]);
    return o;
}

struct Nunchuk {
    float sx = 0, sy = 0, g[3] = {0, 0, 1};
    bool c = false, z = false;
};
// 6 extension bytes. `passThrough`: as MotionPlus hands them on (two bits moved to make room for its flags).
Nunchuk parseNunchuk(const u8* e, const AccCalib& c, const StickCalib& s, bool passThrough) {
    Nunchuk n;
    n.sx = stickAxis(e[0], s, 0), n.sy = stickAxis(e[1], s, 1);
    int raw[3] = {e[2] << 2, e[3] << 2, e[4] << 2};
    if (passThrough) {
        raw[0] |= (e[5] >> 3) & 2, raw[1] |= (e[5] >> 4) & 2;
        raw[2] = (raw[2] & ~4) | ((e[5] >> 5) & 6);
        n.c = !(e[5] & 8), n.z = !(e[5] & 4);
    } else {
        raw[0] |= (e[5] >> 2) & 3, raw[1] |= (e[5] >> 4) & 3, raw[2] |= (e[5] >> 6) & 3;
        n.c = !(e[5] & 2), n.z = !(e[5] & 1);
    }
    for (int i = 0; i < 3; i++) n.g[i] = (raw[i] - c.zero[i]) / (c.one[i] - c.zero[i]);
    return n;
}

// MotionPlus: three 14-bit rates (yaw, roll, pitch), each with a slow/fast flag. Degrees a second.
struct Gyro {
    float yaw = 0, roll = 0, pitch = 0;
};
Gyro parseMotionPlus(const u8* e) {
    auto rate = [](int v, bool slow) {
        const float d = static_cast<float>(v - 8192) / (8192.0f / 595.0f);
        return slow ? d : d * (2000.0f / 440.0f);
    };
    Gyro g;
    g.yaw = rate(e[0] | (e[3] & 0xFC) << 6, e[3] & 2);
    g.roll = rate(e[1] | (e[4] & 0xFC) << 6, e[4] & 2);
    g.pitch = rate(e[2] | (e[5] & 0xFC) << 6, e[3] & 1);
    return g;
}

struct Dot {
    float x = 0, y = 0;
    bool seen = false;
};
// 10 IR bytes, the camera's Basic mode: two pairs of dots, 10 bits a coordinate; 0xFF bytes for a
// dot not seen. Only the first two are used (a sensor bar is two lights).
void parseIrBasic(const u8* p, Dot out[2]) {
    const int x1 = p[0] | ((p[2] >> 4) & 3) << 8, y1 = p[1] | ((p[2] >> 6) & 3) << 8;
    const int x2 = p[3] | (p[2] & 3) << 8, y2 = p[4] | ((p[2] >> 2) & 3) << 8;
    out[0] = {static_cast<float>(x1), static_cast<float>(y1), !(p[0] == 0xFF && p[1] == 0xFF) && y1 < 768};
    out[1] = {static_cast<float>(x2), static_cast<float>(y2), !(p[3] == 0xFF && p[4] == 0xFF) && y2 < 768};
}

// The pointer from the sensor bar's two dots. The camera's picture is mirrored (pointing right moves
// the dots left), so x is flipped first; then the pointer is where the middle of the two dots sits,
// with the picture turned so the bar lies level (the remote may be rolled in the hand). One dot seen
// (the other left the picture): the last spacing between them stands in for the missing one.
struct IrPointer {
    Dot last[2];          // left and right, in the flipped picture
    float spacing[2] = {0, 0};
    bool haveSpacing = false;
    int missed = 1000;

    struct Out {
        bool valid = false;
        float x = 0, y = 0, horizonX = 1, horizonY = 0, dist = 1;
        int dots = 0;
    };
    Out step(const Dot raw[2], const WiiRemoteSettings& s) {
        Out o;
        Dot d[2];
        int n = 0;
        for (int i = 0; i < 2; i++)
            if (raw[i].seen) d[n++] = {kCamW - raw[i].x, raw[i].y, true};
        o.dots = n;
        Dot l, r;
        if (n == 2) {
            l = d[0].x <= d[1].x ? d[0] : d[1], r = d[0].x <= d[1].x ? d[1] : d[0];
            spacing[0] = r.x - l.x, spacing[1] = r.y - l.y, haveSpacing = true;
        } else if (n == 1 && haveSpacing && missed < 100) {
            // which one is it: the one nearer where each was last
            const float dl = std::hypot(d[0].x - last[0].x, d[0].y - last[0].y), dr = std::hypot(d[0].x - last[1].x, d[0].y - last[1].y);
            if (dl <= dr) l = d[0], r = {d[0].x + spacing[0], d[0].y + spacing[1], true};
            else r = d[0], l = {d[0].x - spacing[0], d[0].y - spacing[1], true};
        } else {
            missed = std::min(missed + 1, 1000);
            return o;
        }
        missed = 0, last[0] = l, last[1] = r;
        const float ang = std::atan2(r.y - l.y, r.x - l.x);
        const float mx = (l.x + r.x) * 0.5f - kCamW * 0.5f, my = (l.y + r.y) * 0.5f - kCamH * 0.5f;
        const float ca = std::cos(-ang), sa = std::sin(-ang);
        const float ux = mx * ca - my * sa, uy = mx * sa + my * ca;
        // The camera sees about twice what the screen fills, so a screen's width is about 0.6 of its
        // picture. The bar sits a little above or below the screen, not at its middle.
        const float gain = 1.6f * s.sensitivity;
        o.x = ux / (kCamW * 0.5f) * gain, o.y = uy / (kCamH * 0.5f) * gain + (s.barAbove ? -0.25f : 0.25f) * gain;
        if (s.invertX) o.x = -o.x;
        if (s.invertY) o.y = -o.y;
        o.x = std::clamp(o.x, -1.2f, 1.2f), o.y = std::clamp(o.y, -1.2f, 1.2f);
        o.horizonX = std::cos(ang), o.horizonY = std::sin(ang);
        // (a 20 cm bar, a camera about 41 degrees wide)
        const float sep = std::max(std::hypot(spacing[0], spacing[1]), 1.0f);
        o.dist = std::clamp(0.2f / (2.0f * std::tan(sep / 1024.0f * (41.0f * kPi / 180.0f) * 0.5f)), 0.2f, 6.0f);
        o.valid = true;
        return o;
    }
};

// The pointer from the gyroscope: it moves by the remote's turn, from the middle. A gyroscope at
// rest still reads something, often too much to learn on the fly: its first second's readings
// (the remote held still) are taken as that, and small changes are learned while it stays still.
struct GyroPointer {
    float x = 0, y = 0, biasYaw = 0, biasPitch = 0;
    float sumYaw = 0, sumPitch = 0, sumTime = 0;
    bool calibrated = false;
    void centre() { x = y = 0; }
    void recalibrate() { centre(), calibrated = false, sumYaw = sumPitch = sumTime = 0; }
    void step(const Gyro& g, float dt, const WiiRemoteSettings& s) {
        if (!calibrated) {  // (the pointer stays in the middle meanwhile)
            sumYaw += g.yaw * dt, sumPitch += g.pitch * dt, sumTime += dt;
            if (sumTime >= 1.0f) biasYaw = sumYaw / sumTime, biasPitch = sumPitch / sumTime, calibrated = true;
            return;
        }
        constexpr float kStill = 4.0f;  // degrees a second
        if (std::fabs(g.yaw - biasYaw) < kStill && std::fabs(g.pitch - biasPitch) < kStill) {
            const float k = std::min(1.0f, dt * 0.5f);
            biasYaw += (g.yaw - biasYaw) * k, biasPitch += (g.pitch - biasPitch) * k;
        }
        const float yaw = g.yaw - biasYaw, pitch = g.pitch - biasPitch;
        const float gain = s.sensitivity / 20.0f;  // about 20 degrees cross half the screen
        // (a remote tipped up reads a negative pitch rate, and the pointer's y grows downwards)
        float dx = std::fabs(yaw) > 1.0f ? -yaw * gain * dt : 0.0f, dy = std::fabs(pitch) > 1.0f ? pitch * gain * dt : 0.0f;
        if (s.invertX) dx = -dx;
        if (s.invertY) dy = -dy;
        x = std::clamp(x + dx, -1.0f, 1.0f), y = std::clamp(y + dy, -1.0f, 1.0f);
    }
};

std::mutex gStatusLock;
std::string gStatus = "off";
void setStatus(const std::string& s) {
    std::lock_guard<std::mutex> g(gStatusLock);
    gStatus = s;
}

std::string hex(const u8* p, int n) {
    std::string s;
    char b[4];
    for (int i = 0; i < n; i++) std::snprintf(b, sizeof b, "%02X ", p[i]), s += b;
    return s;
}

// ---------------------------------------------------------------- transports

struct HidTransport : WiiTransport {
    SDL_hid_device* dev = nullptr;
    ~HidTransport() override {
        if (dev) SDL_hid_close(dev);
    }
    int read(u8* buf, int room, int timeoutMs) override { return SDL_hid_read_timeout(dev, buf, static_cast<size_t>(room), timeoutMs); }
    bool write(const u8* data, int size) override { return SDL_hid_write(dev, data, static_cast<size_t>(size)) >= 0; }
};

// A stand-in remote with a Nunchuk (testing): it answers the setup as a remote does and sends data
// reports every 10 ms, following G2C_WIIMOTE_SIM="t:cmd,t:cmd,...", t in seconds since it was opened:
//   btn=<hex>          the remote's buttons (WPAD bits)          acc=x|y|z   its acceleration in g, its own axes
//   ir=x1|y1|x2|y2     the camera's two dots (ir=none: no dots)  stick=x|y   the Nunchuk's stick, -1..1
//   nbtn=<c><z>        the Nunchuk's C and Z, e.g. nbtn=01       nacc=x|y|z  the Nunchuk's acceleration
//   unplug=1           the Nunchuk pulled out (a status report follows)
struct SimTransport : WiiTransport {
    struct Step {
        double t;
        std::string cmd;
    };
    std::vector<Step> steps;
    std::size_t next = 0;
    Clock::time_point t0 = Clock::now(), nextReport = Clock::now();
    std::map<u32, u8> mem;
    std::deque<std::vector<u8>> replies;
    bool reporting = false, nunchuk = true;
    u32 buttons = 0;
    float acc[3] = {0, 0, 1}, nacc[3] = {0, 0, 1}, stick[2] = {0, 0};
    Dot dots[2];
    bool nc = false, nz = false;
    std::vector<u8> writes;  // every byte written, for the self-test

    explicit SimTransport(const std::string& script) {
        for (std::size_t p = 0; p < script.size();) {
            const std::size_t q = std::min(script.find(',', p), script.size()), c = script.find(':', p);
            if (c != std::string::npos && c < q) steps.push_back({std::strtod(script.c_str() + p, nullptr), script.substr(c + 1, q - c - 1)});
            p = q + 1;
        }
        const u8 cal[8] = {0x80, 0x80, 0x80, 0x00, 0x9A, 0x9A, 0x9A, 0x00};  // 512 at rest, 616 at 1 g
        for (int i = 0; i < 8; i++) mem[kEepromCalib + i] = cal[i];
        const u8 id[6] = {0x00, 0x00, 0xA4, 0x20, 0x00, 0x00};
        for (int i = 0; i < 6; i++) mem[kRegExtId + i] = id[i];
        const u8 ncal[16] = {0x80, 0x80, 0x80, 0x00, 0xB3, 0xB3, 0xB3, 0x00, 0xE0, 0x20, 0x80, 0xE0, 0x20, 0x80, 0, 0};
        for (int i = 0; i < 16; i++) mem[kRegExtCalib + i] = ncal[i];
    }
    void apply(const std::string& cmd) {
        const std::size_t eq = cmd.find('=');
        if (eq == std::string::npos) return;
        const std::string k = cmd.substr(0, eq), v = cmd.substr(eq + 1);
        float f[4] = {};
        const int n = std::sscanf(v.c_str(), "%f|%f|%f|%f", &f[0], &f[1], &f[2], &f[3]);
        if (k == "btn") buttons = static_cast<u32>(std::strtoul(v.c_str(), nullptr, 16));
        else if (k == "acc" && n >= 3) std::copy(f, f + 3, acc);
        else if (k == "nacc" && n >= 3) std::copy(f, f + 3, nacc);
        else if (k == "stick" && n >= 2) stick[0] = f[0], stick[1] = f[1];
        else if (k == "ir" && n >= 4) dots[0] = {f[0], f[1], true}, dots[1] = {f[2], f[3], true};
        else if (k == "ir") dots[0].seen = dots[1].seen = false;
        else if (k == "nbtn" && v.size() >= 2) nc = v[0] == '1', nz = v[1] == '1';
        else if (k == "unplug") nunchuk = v != "1", replies.push_back(status());
    }
    std::vector<u8> status() const { return {kInStatus, static_cast<u8>(buttons), static_cast<u8>(buttons >> 8), static_cast<u8>(nunchuk ? 0x12 : 0x10), 0, 0, 0xA0}; }
    std::vector<u8> report() const {
        std::vector<u8> r(22, 0);
        r[0] = kInData;
        const int raw[3] = {static_cast<int>(std::lround(512 + acc[0] * 104)), static_cast<int>(std::lround(512 + acc[1] * 104)), static_cast<int>(std::lround(512 + acc[2] * 104))};
        r[1] = static_cast<u8>((buttons & 0x1F) | (raw[0] & 3) << 5);
        r[2] = static_cast<u8>(((buttons >> 8) & 0x9F) | ((raw[1] >> 1) & 1) << 5 | ((raw[2] >> 1) & 1) << 6);
        for (int i = 0; i < 3; i++) r[3 + i] = static_cast<u8>(std::clamp(raw[i], 0, 1023) >> 2);
        u8* ir = &r[6];
        std::memset(ir, 0xFF, 10);
        const int x1 = static_cast<int>(dots[0].x), y1 = static_cast<int>(dots[0].y), x2 = static_cast<int>(dots[1].x), y2 = static_cast<int>(dots[1].y);
        if (dots[0].seen) ir[0] = static_cast<u8>(x1), ir[1] = static_cast<u8>(y1);
        if (dots[1].seen) ir[3] = static_cast<u8>(x2), ir[4] = static_cast<u8>(y2);
        ir[2] = static_cast<u8>((dots[0].seen ? (y1 >> 8 & 3) << 6 | (x1 >> 8 & 3) << 4 : 0xF0) | (dots[1].seen ? (y2 >> 8 & 3) << 2 | (x2 >> 8 & 3) : 0x0F));
        u8* e = &r[16];
        if (nunchuk) {
            e[0] = static_cast<u8>(std::clamp(0x80 + static_cast<int>(stick[0] * 0x60), 0, 255));
            e[1] = static_cast<u8>(std::clamp(0x80 + static_cast<int>(stick[1] * 0x60), 0, 255));
            const int nr[3] = {static_cast<int>(std::lround(512 + nacc[0] * 204)), static_cast<int>(std::lround(512 + nacc[1] * 204)), static_cast<int>(std::lround(512 + nacc[2] * 204))};
            for (int i = 0; i < 3; i++) e[2 + i] = static_cast<u8>(std::clamp(nr[i], 0, 1023) >> 2);
            e[5] = static_cast<u8>((nr[2] & 3) << 6 | (nr[1] & 3) << 4 | (nr[0] & 3) << 2 | (nc ? 0 : 2) | (nz ? 0 : 1));
        } else {
            std::memset(e, 0xFF, 6);
        }
        return r;
    }
    int read(u8* buf, int room, int timeoutMs) override {
        const double now = std::chrono::duration<double>(Clock::now() - t0).count();
        while (next < steps.size() && steps[next].t <= now) apply(steps[next++].cmd);
        std::vector<u8> out;
        if (!replies.empty()) {
            out = std::move(replies.front()), replies.pop_front();
        } else if (reporting) {
            const auto wake = std::min(nextReport, Clock::now() + std::chrono::milliseconds(timeoutMs));
            std::this_thread::sleep_until(wake);
            if (Clock::now() < nextReport) return 0;
            nextReport = Clock::now() + std::chrono::milliseconds(10);
            out = report();
        } else {
            std::this_thread::sleep_for(std::chrono::milliseconds(std::min(timeoutMs, 5)));
            return 0;
        }
        const int n = std::min(room, static_cast<int>(out.size()));
        std::memcpy(buf, out.data(), static_cast<size_t>(n));
        return n;
    }
    bool write(const u8* d, int size) override {
        writes.insert(writes.end(), d, d + size);
        if (size < 2) return true;
        const u8 b0 = static_cast<u8>(buttons), b1 = static_cast<u8>(buttons >> 8);
        if (d[0] == kOutMode && size >= 3) reporting = d[2] == kInData;
        else if (d[0] == kOutStatus) replies.push_back(status());
        else if (d[0] == kOutWrite && size >= 22) {
            const u32 addr = static_cast<u32>(d[2] << 16 | d[3] << 8 | d[4]);
            for (int i = 0; i < std::min<int>(d[5], 16); i++) mem[addr + i] = d[6 + i];
            replies.push_back({kInAck, b0, b1, kOutWrite, 0});
        } else if (d[0] == kOutRead && size >= 7) {
            const u32 addr = static_cast<u32>(d[2] << 16 | d[3] << 8 | d[4]);
            int left = d[5] << 8 | d[6];
            if ((addr & 0xFF0000) == (kRegMotionPlusId & 0xFF0000)) {  // no MotionPlus: an error reply
                replies.push_back({kInRead, b0, b1, 0x07, static_cast<u8>(addr >> 8), static_cast<u8>(addr), 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0});
                return true;
            }
            for (u32 at = addr; left > 0; at += 16, left -= 16) {
                std::vector<u8> r(22, 0);
                const int n = std::min(left, 16);
                r[0] = kInRead, r[1] = b0, r[2] = b1, r[3] = static_cast<u8>((n - 1) << 4), r[4] = static_cast<u8>(at >> 8), r[5] = static_cast<u8>(at);
                for (int i = 0; i < n; i++) {
                    const auto it = mem.find(at + i);
                    r[6 + i] = it == mem.end() ? 0 : it->second;
                }
                replies.push_back(std::move(r));
            }
        }
        return true;
    }
};

// A remote that is listed but never answers (testing: G2C_WIIMOTE_SIM_DEAD=1 puts one first)
struct DeadTransport : WiiTransport {
    int read(u8*, int, int timeoutMs) override {
        std::this_thread::sleep_for(std::chrono::milliseconds(std::min(timeoutMs, 5)));
        return 0;
    }
    bool write(const u8*, int) override { return true; }
};

}  // namespace

// ---------------------------------------------------------------- one connected remote

struct WiiRemote::Session {
    WiiTransport& io;
    WiiRemote& owner;
    WiiRemoteSettings settings;
    AccCalib calib, nunCalib;
    StickCalib stickCalib;
    bool extension = false, nunchuk = false, motionPlus = false, motionPlusOn = false, irOn = false, rumble = false;
    bool raw = std::getenv("G2C_WIIMOTE_RAW") != nullptr;
    int rawLeft = 400;  // (reports logged: a few seconds' worth, then every 100th)
    long long reports = 0;
    IrPointer ir;
    GyroPointer gyro;
    Nunchuk nun;            // the last Nunchuk data (with MotionPlus on it comes every other report)
    Clock::time_point lastGyro{}, lastData = Clock::now(), lastDot = Clock::now(), connectedAt = Clock::now(), lastStatus = Clock::now();
    int battery = -1;
    bool everDot = false, oneWas = false;
    std::string name = "Wii Remote";

    Session(WiiTransport& t, WiiRemote& o, const WiiRemoteSettings& s) : io(t), owner(o), settings(s) {}
    void log(const std::string& s) const {
        if (owner.mLog) owner.mLog("[wiimote] " + s);
    }

    bool send(std::vector<u8> r) {
        if (r.size() >= 2) r[1] = static_cast<u8>((r[1] & ~1) | (rumble ? 1 : 0));  // every report carries the rumble bit
        if (raw) log("out " + hex(r.data(), static_cast<int>(r.size())));
        return io.write(r.data(), static_cast<int>(r.size()));
    }
    // Reads until a report `id` that `want` accepts arrives; data reports that come first are parsed
    // as usual. False after `ms` without one, or when the remote is gone.
    bool waitFor(u8 id, int ms, std::vector<u8>& out, const std::function<bool(const u8*)>& want = nullptr) {
        const auto until = Clock::now() + std::chrono::milliseconds(ms);
        u8 buf[32];
        while (Clock::now() < until && !owner.mQuit) {
            const int n = io.read(buf, sizeof buf, 20);
            if (n < 0) return false;
            if (n == 0) continue;
            if (buf[0] == id && (!want || want(buf))) {
                out.assign(buf, buf + n);
                return true;
            }
            handle(buf, n, false);
        }
        return false;
    }
    bool writeReg(u32 addr, std::initializer_list<u8> data) {
        std::vector<u8> r(22, 0);
        r[0] = kOutWrite, r[1] = addr >= 0xA00000 ? 0x04 : 0x00;
        r[2] = static_cast<u8>(addr >> 16), r[3] = static_cast<u8>(addr >> 8), r[4] = static_cast<u8>(addr), r[5] = static_cast<u8>(data.size());
        std::copy(data.begin(), data.end(), r.begin() + 6);
        if (!send(r)) return false;
        std::vector<u8> ack;
        if (!waitFor(kInAck, 400, ack, [](const u8* b) { return b[3] == kOutWrite; })) return false;
        return ack.size() >= 5 && ack[4] == 0;
    }
    bool readMem(u32 addr, int size, std::vector<u8>& out) {
        out.clear();
        if (!send({kOutRead, static_cast<u8>(addr >= 0xA00000 ? 0x04 : 0x00), static_cast<u8>(addr >> 16), static_cast<u8>(addr >> 8), static_cast<u8>(addr), static_cast<u8>(size >> 8), static_cast<u8>(size)}))
            return false;
        while (static_cast<int>(out.size()) < size) {
            std::vector<u8> r;
            if (!waitFor(kInRead, 400, r) || r.size() < 22) return false;
            if (r[3] & 0x0F) return false;  // (an error: nothing at that address)
            const int n = (r[3] >> 4) + 1;
            out.insert(out.end(), r.begin() + 6, r.begin() + 6 + n);
        }
        out.resize(static_cast<size_t>(size));
        return true;
    }
    bool sendMode() { return send({kOutMode, 0x04, kInData}); }  // continuous reports, 0x37
    bool sendLeds() { return send({kOutLeds, 0x10}); }           // player 1's light

    bool wantIr() const { return settings.pointer == WiiRemoteSettings::Auto || settings.pointer == WiiRemoteSettings::SensorBar; }

    // The camera, in the order it has to be set up: both enable reports, then its registers
    // (sensitivity as the Wii's level 3, Basic mode: 10 bytes for the dots, what report 0x37 carries).
    bool startIr() {
        const auto pause = [] { std::this_thread::sleep_for(std::chrono::milliseconds(50)); };
        if (!send({kOutIr1, 0x04}) || !send({kOutIr2, 0x04})) return false;
        pause();
        bool ok = writeReg(kRegIrOn, {0x08});
        pause();
        ok = ok && writeReg(kRegIrBlock1, {0x02, 0x00, 0x00, 0x71, 0x01, 0x00, 0xAA, 0x00, 0x64});
        pause();
        ok = ok && writeReg(kRegIrBlock2, {0x63, 0x03});
        pause();
        ok = ok && writeReg(kRegIrMode, {0x01});
        pause();
        ok = ok && writeReg(kRegIrOn, {0x08});
        irOn = ok;
        log(ok ? "IR camera on (Basic mode, sensitivity 3)" : "IR camera: setup failed, no sensor-bar pointer");
        return ok;
    }
    // What is plugged into the remote. The Nunchuk is started without its encryption.
    void setupExtension() {
        nunchuk = false;
        if (!extension) {
            log("no extension (plug a Nunchuk in to move)");
            return;
        }
        std::vector<u8> id, cal;
        for (int tries = 0;; tries++) {
            if (!writeReg(kRegExtInit1, {0x55}) || !writeReg(kRegExtInit2, {0x00})) {
                log("extension: setup failed");
                return;
            }
            if (!readMem(kRegExtId, 6, id)) {
                log("extension: its type could not be read");
                return;
            }
            // A MotionPlus an earlier run switched on (the remote not turned off since) answers in the
            // extension's place. The 0x55 above switches it off; what is plugged into it is back a moment later.
            const bool motionPlusStillOn = id[2] == 0xA4 && id[3] == 0x20 && id[5] == 0x05;
            if (!motionPlusStillOn || tries == 3) break;
            std::this_thread::sleep_for(std::chrono::milliseconds(300));
        }
        if (id[2] == 0xA4 && id[3] == 0x20 && id[4] == 0x00 && id[5] == 0x00) {
            nunchuk = true;
            if (readMem(kRegExtCalib, 16, cal)) nunCalib = parseAccCalib(cal.data()), stickCalib = parseStickCalib(cal.data() + 8);
            else nunCalib = AccCalib{};
            if (!nunCalib.valid) nunCalib.one[0] = nunCalib.one[1] = nunCalib.one[2] = 716;  // (a Nunchuk's usual scale)
            log(std::string("extension: Nunchuk") + (nunCalib.valid ? "" : " (no calibration, defaults used)"));
        } else {
            log("extension: not a Nunchuk (" + hex(id.data(), 6) + "), ignored");
        }
    }
    // MotionPlus (built into a Wii Remote Plus, or plugged in): there when its own ID answers.
    void findMotionPlus() {
        std::vector<u8> id;
        motionPlus = readMem(kRegMotionPlusId, 6, id) && id[2] == 0xA6 && id[3] == 0x20 && id[5] == 0x05;
        if (motionPlus) name = "Wii Remote with MotionPlus", log("MotionPlus found");
    }
    // Its data takes the extension's place in the reports; with a Nunchuk, the two take turns.
    void startMotionPlus() {
        if (!motionPlus || motionPlusOn) return;
        motionPlusOn = writeReg(kRegMotionPlusOn, {static_cast<u8>(nunchuk ? 0x05 : 0x04)});
        log(motionPlusOn ? "MotionPlus on: the pointer follows the gyroscope (button 1, the remote held still, centres it)" : "MotionPlus: could not be switched on");
        gyro.recalibrate();
    }

    void tellStatus() const {
        setStatus(std::string("connected") + (nunchuk ? ", Nunchuk" : ", no Nunchuk") + (battery >= 0 ? ", battery " + std::to_string(battery) + "%" : ""));
    }

    bool connect() {
        if (!sendLeds()) return false;
        std::vector<u8> st;
        if (!send({kOutStatus, 0x00}) || !waitFor(kInStatus, 1000, st) || st.size() < 7) return false;
        extension = st[3] & 0x02, battery = std::clamp(st[6] * 100 / 200, 0, 100);
        std::vector<u8> cal;
        if (readMem(kEepromCalib, 8, cal)) calib = parseAccCalib(cal.data());
        log(std::string("connected, battery ") + std::to_string(battery) + "%" + (calib.valid ? "" : ", no accelerometer calibration (defaults used)"));
        setupExtension();
        findMotionPlus();
        if (wantIr()) startIr();
        if (settings.pointer == WiiRemoteSettings::Gyro) startMotionPlus();
        connectedAt = lastDot = lastData = lastStatus = Clock::now();
        tellStatus();
        return sendMode();
    }

    void publish(const Core& core, const IrPointer::Out& p) {
        WiiRemoteState s;
        s.connected = true, s.nunchuk = nunchuk, s.motionPlus = motionPlus, s.battery = battery, s.name = name;
        s.buttons = core.buttons | (nunchuk && nun.z ? 0x2000u : 0u) | (nunchuk && nun.c ? 0x4000u : 0u);
        toKpad(core.g, s.acc);
        if (nunchuk) s.stickX = nun.sx, s.stickY = nun.sy, toKpad(nun.g, s.nunchukAcc);
        s.dots = p.dots, s.horizonX = p.horizonX, s.horizonY = p.horizonY, s.dist = p.dist;
        if (p.valid) s.pointerValid = true, s.pointerX = p.x, s.pointerY = p.y;
        else if (motionPlusOn && settings.pointer != WiiRemoteSettings::Off) s.pointerValid = true, s.gyroPointer = true, s.pointerX = gyro.x, s.pointerY = gyro.y;
        std::lock_guard<std::mutex> g(owner.mLock);
        owner.mState = s;
    }

    void handle(const u8* b, int n, bool inLoop) {
        if (raw && (b[0] != kInData || rawLeft > 0 || reports % 100 == 0)) {
            if (b[0] == kInData) rawLeft--;
            log("in  " + hex(b, n));
        }
        if (b[0] == kInStatus && n >= 7) {
            // (an extension plugged in or pulled out, or the answer to a battery check: either way the
            // remote stops its data reports until the mode is sent again)
            const bool ext = b[3] & 0x02;
            battery = std::clamp(b[6] * 100 / 200, 0, 100);
            if (inLoop && ext != extension) {
                extension = ext, motionPlusOn = false;
                log(ext ? "an extension was plugged in" : "the extension was pulled out");
                setupExtension();
                findMotionPlus();  // (a MotionPlus with a Nunchuk in it shows up as the Nunchuk being plugged in)
                if (settings.pointer == WiiRemoteSettings::Gyro) startMotionPlus();
            }
            if (inLoop) sendMode(), tellStatus();
            return;
        }
        if (b[0] != kInData || n < 22) return;
        reports++, lastData = Clock::now();
        const Core core = parseCore(b + 1, calib);
        Dot dots[2];
        IrPointer::Out p;
        if (irOn) {
            parseIrBasic(b + 6, dots);
            p = ir.step(dots, settings);
            if (p.dots) lastDot = lastData, everDot = true;
        }
        const u8* e = b + 16;
        if (motionPlusOn) {
            if (e[5] & 0x02) {  // MotionPlus's own data
                const float dt = lastGyro.time_since_epoch().count() ? std::min(std::chrono::duration<float>(lastData - lastGyro).count(), 0.1f) : 0.0f;
                lastGyro = lastData;
                gyro.step(parseMotionPlus(e), dt, settings);
            } else if (nunchuk) {
                nun = parseNunchuk(e, nunCalib, stickCalib, true);
            }
            const bool one = core.buttons & 0x200;
            if (one && !oneWas) gyro.recalibrate();
            oneWas = one;
        } else if (nunchuk) {
            nun = parseNunchuk(e, nunCalib, stickCalib, false);
        }
        publish(core, p);
    }

    // True while the remote is there. Leaves when it stops answering.
    void loop() {
        u8 buf[32];
        while (!owner.mQuit) {
            if (owner.mSettingsChanged.exchange(false)) {
                std::lock_guard<std::mutex> g(owner.mLock);
                const int was = settings.pointer;
                settings = owner.mSettings;
                if (!settings.enabled) return;
                if (was != settings.pointer && settings.pointer == WiiRemoteSettings::Gyro) startMotionPlus(), sendMode();
                if (was != settings.pointer && wantIr() && !irOn) startIr(), sendMode();
            }
            const bool want = owner.mRumble.load() && settings.rumble;
            if (want != rumble) {
                rumble = want;
                if (!sendLeds()) return;  // (any report carries the bit)
            }
            const int n = io.read(buf, sizeof buf, 20);
            if (n < 0) return;
            const auto now = Clock::now();
            if (n > 0) handle(buf, n, true);
            if (now - lastData > std::chrono::seconds(3)) {
                log("no data for 3 s: the remote went away");
                return;
            }
            // Auto: no sensor bar seen in the first 6 s and a gyroscope is there, so aim with that
            // (the camera stays on: its dots take the pointer back whenever they show up)
            if (settings.pointer == WiiRemoteSettings::Auto && motionPlus && !motionPlusOn && !everDot && now - connectedAt > std::chrono::seconds(6)) {
                log("no sensor bar seen");
                startMotionPlus();
                if (!sendMode()) return;
            }
            if (now - lastStatus > std::chrono::seconds(60)) {  // the battery
                lastStatus = now;
                if (!send({kOutStatus, 0x00})) return;
            }
        }
    }
};

// ---------------------------------------------------------------- the remote, as the launcher sees it

WiiRemote::WiiRemote() = default;
WiiRemote::~WiiRemote() { stop(); }

void WiiRemote::start(const WiiRemoteSettings& settings, Log log) {
    if (mStarted) return;
    mSettings = settings, mLog = std::move(log), mStarted = true, mQuit = false;
    mThread = std::thread([this] { guarded("the Wii Remote thread", [this] { run(); }); });
}

void WiiRemote::stop() {
    if (!mStarted) return;
    mQuit = true;
    if (mThread.joinable()) mThread.join();
    mStarted = false;
}

void WiiRemote::setSettings(const WiiRemoteSettings& settings) {
    std::lock_guard<std::mutex> g(mLock);
    mSettings = settings;
    mSettingsChanged = true;
}

void WiiRemote::setRumble(bool on) { mRumble = on; }

std::string WiiRemote::statusText() {
    std::lock_guard<std::mutex> g(gStatusLock);
    return gStatus;
}

WiiRemoteState WiiRemote::state() const {
    std::lock_guard<std::mutex> g(mLock);
    return mState;
}

// Every remote listed, opened. Windows lists a paired remote even while it is switched off, and a
// DolphinBar lists its empty places: such a one opens and then never answers, which connect()
// finds out, so run() goes on to the next.
std::vector<std::unique_ptr<WiiTransport>> WiiRemote::open() {
    std::vector<std::unique_ptr<WiiTransport>> found;
    if (const char* sim = std::getenv("G2C_WIIMOTE_SIM")) {
        if (std::getenv("G2C_WIIMOTE_SIM_DEAD")) found.push_back(std::make_unique<DeadTransport>());
        found.push_back(std::make_unique<SimTransport>(sim));
        return found;
    }
    static bool hidReady = SDL_hid_init() == 0;
    if (!hidReady) return found;
    SDL_hid_device_info* list = SDL_hid_enumerate(kVendor, 0);
    std::string paths;
    for (SDL_hid_device_info* d = list; d; d = d->next) {
        if (d->product_id != kProductOld && d->product_id != kProductNew) continue;
        if (SDL_hid_device* dev = SDL_hid_open_path(d->path)) {
            auto t = std::make_unique<HidTransport>();
            t->dev = dev;
            found.push_back(std::move(t));
            char m[32];
            std::snprintf(m, sizeof m, "\n  %04X at ", d->product_id);
            paths += std::string(m) + d->path;
        }
    }
    SDL_hid_free_enumeration(list);
    static std::string lastPaths;
    if (paths != lastPaths) {  // (said once, and again when the list changes)
        lastPaths = paths;
        if (mLog && !paths.empty()) mLog("[wiimote] " + std::to_string(found.size()) + " listed, the first that answers is used:" + paths);
    }
    return found;
}

void WiiRemote::run() {
    bool wasConnected = false;
    while (!mQuit) {
        WiiRemoteSettings settings;
        {
            std::lock_guard<std::mutex> g(mLock);
            settings = mSettings;
        }
        setStatus(settings.enabled ? "looking for one" : "off");
        if (settings.enabled) {
            std::vector<std::unique_ptr<WiiTransport>> listed = open();
            for (std::size_t i = 0; i < listed.size() && !mQuit; i++) {
                Session s(*listed[i], *this, settings);
                if (!s.connect()) continue;  // (switched off, or an empty place: the next one)
                for (std::size_t k = 0; k < listed.size(); k++)
                    if (k != i) listed[k].reset();  // (the others are let go)
                wasConnected = true;
                s.loop();
                s.rumble = false;
                s.send({kOutLeds, 0x10});  // (rumble off on the way out)
                break;
            }
            {
                std::lock_guard<std::mutex> g(mLock);
                mState = WiiRemoteState{};
            }
            if (wasConnected && mLog) mLog("[wiimote] disconnected");
            wasConnected = false;
        }
        // (looked for again every 3 s; in pieces, so stop() doesn't wait)
        for (int i = 0; i < 30 && !mQuit; i++) std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
}

// ---------------------------------------------------------------- self-test

namespace {
void setEnv(const char* name, const char* value) {
#ifdef _WIN32
    _putenv_s(name, value);  // (an empty value removes it)
#else
    if (*value) setenv(name, value, 1);
    else unsetenv(name);
#endif
}
}  // namespace

bool WiiRemote::selfTest(std::string& report) {
    bool all = true;
    auto check = [&](const char* what, bool ok, const std::string& got) {
        report += std::string(ok ? "ok    " : "FAIL  ") + what + ": " + got + "\n";
        all = all && ok;
    };
    auto vec = [](const float* v, int n) {
        std::string s;
        char b[24];
        for (int i = 0; i < n; i++) std::snprintf(b, sizeof b, "%s%.2f", i ? " " : "", v[i]), s += b;
        return s;
    };
    auto close = [](float a, float b, float tol = 0.03f) { return std::fabs(a - b) <= tol; };
    const u8 calBytes[8] = {0x80, 0x80, 0x80, 0x00, 0x9A, 0x9A, 0x9A, 0x00};
    const AccCalib cal = parseAccCalib(calBytes);
    check("calibration block", cal.valid && cal.zero[0] == 512 && cal.one[2] == 616, vec(cal.zero, 3) + " / " + vec(cal.one, 3));

    SimTransport sim("");
    WiiRemoteSettings set;
    float k[3];
    // The two poses the game's stick stand-ins report (machine.cpp, KPADReadEx)
    sim.acc[0] = 0, sim.acc[1] = 0, sim.acc[2] = 1;
    std::vector<u8> r = sim.report();
    Core c = parseCore(r.data() + 1, cal);
    toKpad(c.g, k);
    check("flat, pointing at the screen -> (0, -1, 0)", close(k[0], 0) && close(k[1], -1) && close(k[2], 0), vec(k, 3));
    sim.acc[0] = 0, sim.acc[1] = -1, sim.acc[2] = 0;
    r = sim.report();
    c = parseCore(r.data() + 1, cal);
    toKpad(c.g, k);
    check("held straight up -> (0, 0, -1)", close(k[0], 0) && close(k[1], 0) && close(k[2], -1), vec(k, 3));
    sim.acc[0] = 0, sim.acc[1] = 0, sim.acc[2] = 3;
    r = sim.report();
    c = parseCore(r.data() + 1, cal);
    toKpad(c.g, k);
    check("a 3 g jolt reaches the game", close(k[1], -3, 0.1f), vec(k, 3));

    sim.buttons = 0x0800 | 0x0400 | 0x0001 | 0x8000 | 0x0010;  // A, B, Left, Home, Plus
    sim.acc[2] = 1;
    r = sim.report();
    c = parseCore(r.data() + 1, cal);
    char hb[16];
    std::snprintf(hb, sizeof hb, "%04X", c.buttons);
    check("buttons A B Left Home Plus", c.buttons == sim.buttons, hb);

    const u8 ncal[16] = {0x80, 0x80, 0x80, 0x00, 0xB3, 0xB3, 0xB3, 0x00, 0xE0, 0x20, 0x80, 0xE0, 0x20, 0x80, 0, 0};
    const AccCalib ncalib = parseAccCalib(ncal);
    const StickCalib scal = parseStickCalib(ncal + 8);
    sim.stick[0] = 1, sim.stick[1] = -0.5f, sim.nz = true, sim.nc = false;
    r = sim.report();
    Nunchuk nn = parseNunchuk(r.data() + 16, ncalib, scal, false);
    const float st[2] = {nn.sx, nn.sy};
    check("Nunchuk stick right and half down, Z held", close(nn.sx, 1) && close(nn.sy, -0.5f) && nn.z && !nn.c, vec(st, 2) + (nn.z ? " Z" : "") + (nn.c ? " C" : ""));
    toKpad(nn.g, k);
    check("Nunchuk at rest -> (0, -1, 0)", close(k[0], 0) && close(k[1], -1) && close(k[2], 0), vec(k, 3));

    // The pointer: dots in the middle (less the bar's place above the screen), to one side, rolled, one lost
    IrPointer ip;
    auto point = [&](float x1, float y1, float x2, float y2, bool second = true) {
        sim.dots[0] = {x1, y1, true}, sim.dots[1] = {x2, y2, second};
        const std::vector<u8> rep = sim.report();
        Dot d[2];
        parseIrBasic(rep.data() + 6, d);
        return ip.step(d, set);
    };
    IrPointer::Out o = point(461, 383, 561, 383);
    float pv[2] = {o.x, o.y};
    check("two dots in the middle: pointer at the bar's place", o.valid && o.dots == 2 && close(o.x, 0) && close(o.y, -0.4f, 0.02f), vec(pv, 2));
    o = point(261, 383, 361, 383);  // the dots left in the camera's picture: the remote points right
    pv[0] = o.x, pv[1] = o.y;
    check("dots left in the picture: pointer right", o.valid && o.x > 0.5f, vec(pv, 2));
    o = point(461, 583, 561, 583);
    pv[0] = o.x, pv[1] = o.y;
    check("dots lower in the picture: pointer down", o.valid && o.y > 0.3f, vec(pv, 2));
    const IrPointer::Out level = point(461, 383, 561, 383);
    o = point(476, 348, 546, 418);  // the same middle, the remote rolled 45 degrees
    pv[0] = o.x, pv[1] = o.y;
    check("rolled 45 degrees: the pointer stays", o.valid && close(o.x, level.x, 0.02f) && close(o.y, level.y, 0.02f) && std::fabs(std::fabs(o.horizonY) - 0.707f) < 0.03f, vec(pv, 2));
    point(461, 383, 561, 383);
    o = point(463, 383, 0, 0, false);  // the right dot left the picture
    pv[0] = o.x, pv[1] = o.y;
    check("one dot lost: its spacing is kept", o.valid && o.dots == 1 && close(o.x, level.x - 2.0f / 511.5f * 1.6f, 0.02f), vec(pv, 2));
    sim.dots[0].seen = sim.dots[1].seen = false;
    {
        const std::vector<u8> rep = sim.report();
        Dot d[2];
        parseIrBasic(rep.data() + 6, d);
        o = ip.step(d, set);
    }
    check("no dots: no pointer", !o.valid && o.dots == 0, "invalid");

    const u8 mp[6] = {0x00, 0x00, 0x00, static_cast<u8>(0x80 | 0x03), static_cast<u8>(0x80 | 0x02), 0x82};  // 8192 each, slow
    Gyro g = parseMotionPlus(mp);
    const float gv[3] = {g.yaw, g.roll, g.pitch};
    check("MotionPlus at rest reads 0", close(g.yaw, 0) && close(g.roll, 0) && close(g.pitch, 0), vec(gv, 3));
    const u8 mp2[6] = {0x00, 0x00, 0x00, static_cast<u8>(0xC0 | 0x03), static_cast<u8>(0x80 | 0x02), 0x82};  // yaw 12288, slow
    g = parseMotionPlus(mp2);
    check("MotionPlus yaw 297 degrees a second", close(g.yaw, 297.5f, 1.0f), std::to_string(g.yaw));
    {
        GyroPointer gp;
        gp.recalibrate();
        Gyro rest;
        rest.yaw = 15, rest.pitch = -12;
        for (int i = 0; i < 300; i++) gp.step(rest, 0.01f, set);
        const float at[2] = {gp.x, gp.y};
        check("a gyroscope reading 15 degrees a second at rest: the pointer stays put", close(gp.x, 0) && close(gp.y, 0), vec(at, 2));
        rest.yaw += 40;
        for (int i = 0; i < 25; i++) gp.step(rest, 0.01f, set);
        check("then a turn moves it", gp.x < -0.3f, std::to_string(gp.x));
        rest.yaw -= 40, rest.pitch -= 40;
        for (int i = 0; i < 25; i++) gp.step(rest, 0.01f, set);
        check("the remote tipped up: the pointer goes up", gp.y < -0.3f, std::to_string(gp.y));
    }

    // A whole connection against the stand-in remote: setup, then reports
    {
        setEnv("G2C_WIIMOTE_SIM", "0:btn=0800,0:stick=0|1,0:ir=461|383|561|383");
        WiiRemote remote;
        std::string lines;
        std::mutex lm;
        remote.start(set, [&](const std::string& l) { std::lock_guard<std::mutex> q(lm); lines += "      " + l + "\n"; });
        WiiRemoteState s;
        for (int i = 0; i < 300; i++) {
            s = remote.state();
            if (s.connected && s.pointerValid && s.buttons) break;
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
        remote.stop();
        setEnv("G2C_WIIMOTE_SIM", "");
        std::snprintf(hb, sizeof hb, "%04X", s.buttons);
        check("connects to the stand-in remote", s.connected && s.nunchuk && s.battery == 80, std::string(s.connected ? "connected" : "not connected") + ", battery " + std::to_string(s.battery));
        check("its A, stick up and pointer arrive", s.buttons == 0x0800 && close(s.stickY, 1) && s.pointerValid && close(s.pointerX, 0), std::string(hb) + ", stick y " + std::to_string(s.stickY));
        std::lock_guard<std::mutex> q(lm);
        report += lines;
    }
    // A remote that is listed but never answers comes first: the one after it is used
    {
        setEnv("G2C_WIIMOTE_SIM", "0:btn=0400");
        setEnv("G2C_WIIMOTE_SIM_DEAD", "1");
        WiiRemote remote;
        remote.start(set, nullptr);
        WiiRemoteState s;
        for (int i = 0; i < 500; i++) {
            s = remote.state();
            if (s.connected && s.buttons) break;
            std::this_thread::sleep_for(std::chrono::milliseconds(10));
        }
        remote.stop();
        setEnv("G2C_WIIMOTE_SIM", "");
        setEnv("G2C_WIIMOTE_SIM_DEAD", "");
        std::snprintf(hb, sizeof hb, "%04X", s.buttons);
        check("a silent remote listed first is skipped", s.connected && s.buttons == 0x0400, std::string(s.connected ? "connected, " : "not connected, ") + hb);
    }
    return all;
}

}  // namespace g2c
