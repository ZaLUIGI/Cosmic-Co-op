#include "discord_presence.hpp"
#include "critical.hpp"

#include <atomic>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#endif

namespace g2c::discord {

std::string appId() {
    if (const char* e = std::getenv("G2C_DISCORD_APP_ID"); e && *e) return e;
#ifdef G2C_DISCORD_APP_ID
    return G2C_DISCORD_APP_ID;
#else
    return "";
#endif
}

#ifdef _WIN32
namespace {

// Discord's local RPC: frames of {opcode, length} (little-endian u32s) and JSON.
enum Op : uint32_t { kHandshake = 0, kFrame = 1, kClose = 2, kPing = 3, kPong = 4 };

struct State {
    std::mutex m;
    DiscordActivity want;   // what the game shows
    bool enabled = true;
    std::string join;       // a room code joined from Discord, not taken yet
    std::atomic<bool> quit{false};
    std::thread thread;
    bool started = false;
};
State& S() {
    static State s;
    return s;
}

std::string esc(const std::string& t) {
    std::string o;
    for (const unsigned char c : t) {
        if (c == '"' || c == '\\') o += '\\', o += static_cast<char>(c);
        else if (c < 0x20) { char b[8]; std::snprintf(b, sizeof b, "\\u%04x", c); o += b; }
        else o += static_cast<char>(c);
    }
    return o;
}

// The string value of "key" after `from` in a JSON text (the RPC answers are small and flat
// enough for this), "" if none.
std::string field(const std::string& js, const char* key, std::size_t from = 0) {
    const std::string k = std::string("\"") + key + "\"";
    std::size_t p = js.find(k, from);
    if (p == std::string::npos) return "";
    p = js.find(':', p + k.size());
    if (p == std::string::npos) return "";
    p = js.find('"', p);
    if (p == std::string::npos) return "";
    std::string v;
    for (std::size_t i = p + 1; i < js.size() && js[i] != '"'; i++) {
        if (js[i] == '\\' && i + 1 < js.size()) i++;
        v += js[i];
    }
    return v;
}

// A room code is 6 letters or digits: anything else from Discord is ignored.
bool codeLike(const std::string& s) {
    if (s.size() != 6) return false;
    for (const char c : s)
        if (!((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'))) return false;
    return true;
}

// HKCU\Software\Classes\discord-<id>: how Discord starts the game for a Join when it isn't running.
void registerLaunch(const std::string& id) {
    wchar_t exe[MAX_PATH];
    if (!GetModuleFileNameW(nullptr, exe, MAX_PATH)) return;
    const std::wstring key = L"Software\\Classes\\discord-" + std::wstring(id.begin(), id.end());
    const std::wstring cmd = L"\"" + std::wstring(exe) + L"\"";
    const std::wstring name = L"URL:Run game " + std::wstring(id.begin(), id.end()) + L" protocol";
    const auto set = [](const std::wstring& k, const wchar_t* value, const std::wstring& data) {
        HKEY h;
        if (RegCreateKeyExW(HKEY_CURRENT_USER, k.c_str(), 0, nullptr, 0, KEY_WRITE, nullptr, &h, nullptr) != ERROR_SUCCESS) return;
        RegSetValueExW(h, value, 0, REG_SZ, reinterpret_cast<const BYTE*>(data.c_str()), static_cast<DWORD>((data.size() + 1) * sizeof(wchar_t)));
        RegCloseKey(h);
    };
    set(key, nullptr, name);
    set(key, L"URL Protocol", L"");
    set(key + L"\\DefaultIcon", nullptr, std::wstring(exe));
    set(key + L"\\shell\\open\\command", nullptr, cmd);
}

class Pipe {
public:
    ~Pipe() { close(); }
    bool open() {
        // (G2C_DISCORD_PIPE=<name>, testing: only \\.\pipe\<name>, a stand-in for Discord, so a test
        // copy never reaches the Discord app running on this PC)
        static const char* test = std::getenv("G2C_DISCORD_PIPE");
        for (int i = 0; i < 10; i++) {
            const std::wstring name = test ? L"\\\\.\\pipe\\" + std::wstring(test, test + std::strlen(test)) : L"\\\\.\\pipe\\discord-ipc-" + std::to_wstring(i);
            h = CreateFileW(name.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING, 0, nullptr);
            if (h != INVALID_HANDLE_VALUE || test) return h != INVALID_HANDLE_VALUE;
        }
        return false;
    }
    void close() {
        if (h != INVALID_HANDLE_VALUE) CloseHandle(h);
        h = INVALID_HANDLE_VALUE;
        buf.clear();
    }
    bool isOpen() const { return h != INVALID_HANDLE_VALUE; }
    bool send(uint32_t op, const std::string& js) {
        std::vector<char> f(8 + js.size());
        const uint32_t len = static_cast<uint32_t>(js.size());
        std::memcpy(f.data(), &op, 4), std::memcpy(f.data() + 4, &len, 4), std::memcpy(f.data() + 8, js.data(), js.size());
        DWORD n = 0;
        if (!WriteFile(h, f.data(), static_cast<DWORD>(f.size()), &n, nullptr) || n != f.size()) return close(), false;
        return true;
    }
    // One whole frame if there is one (never waits). false: the pipe closed.
    bool recv(uint32_t& op, std::string& js, bool& got) {
        got = false;
        DWORD avail = 0;
        if (!PeekNamedPipe(h, nullptr, 0, nullptr, &avail, nullptr)) return close(), false;
        if (avail) {
            const std::size_t at = buf.size();
            buf.resize(at + avail);
            DWORD n = 0;
            if (!ReadFile(h, buf.data() + at, avail, &n, nullptr)) return close(), false;
            buf.resize(at + n);
        }
        if (buf.size() < 8) return true;
        uint32_t len;
        std::memcpy(&op, buf.data(), 4), std::memcpy(&len, buf.data() + 4, 4);
        if (len > (1u << 20)) return close(), false;
        if (buf.size() < 8 + len) return true;
        js.assign(buf.data() + 8, len);
        buf.erase(buf.begin(), buf.begin() + 8 + len);
        got = true;
        return true;
    }

private:
    HANDLE h = INVALID_HANDLE_VALUE;
    std::vector<char> buf;
};

std::string activityJson(const DiscordActivity& a) {
    std::string j = "{";
    if (!a.details.empty()) j += "\"details\":\"" + esc(a.details) + "\",";
    if (!a.state.empty()) j += "\"state\":\"" + esc(a.state) + "\",";
    if (a.endUnix) j += "\"timestamps\":{\"end\":" + std::to_string(a.endUnix) + "},";
    else if (a.startUnix) j += "\"timestamps\":{\"start\":" + std::to_string(a.startUnix) + "},";
    j += "\"assets\":{\"large_image\":\"logo\",\"large_text\":\"" + esc(a.hover.empty() ? "Cosmic Co-op" : a.hover) + "\"},";
    if (a.partySize > 0 && a.partyMax > 0) {
        // (the party id: the code's hash, so the code itself only goes in the join secret)
        uint32_t h = 2166136261u;
        for (const char c : a.roomCode.empty() ? a.details + a.state : a.roomCode) h = (h ^ static_cast<unsigned char>(c)) * 16777619u;
        char id[16];
        std::snprintf(id, sizeof id, "g2c%08x", h);
        j += "\"party\":{\"id\":\"" + std::string(id) + "\",\"size\":[" + std::to_string(a.partySize) + "," + std::to_string(a.partyMax) + "]},";
        if (!a.roomCode.empty() && a.partySize < a.partyMax) j += "\"secrets\":{\"join\":\"" + esc(a.roomCode) + "\"},";
    }
    j += "\"instance\":false}";
    return j;
}

void run() {
    const std::string id = appId();
    Pipe pipe;
    bool ready = false;
    int nonce = 0;
    std::string sent;  // the activity JSON Discord has ("" none, "-" cleared)
    auto lastSend = std::chrono::steady_clock::now() - std::chrono::hours(1);
    auto nextTry = std::chrono::steady_clock::now();
    const auto cmd = [&](const std::string& body) { return pipe.send(kFrame, "{" + body + ",\"nonce\":\"" + std::to_string(++nonce) + "\"}"); };
    while (!S().quit) {
        const auto now = std::chrono::steady_clock::now();
        bool enabled;
        DiscordActivity want;
        {
            std::lock_guard lk(S().m);
            enabled = S().enabled, want = S().want;
        }
        if (!pipe.isOpen()) {
            ready = false, sent.clear();
            if (enabled && now >= nextTry) {
                nextTry = now + std::chrono::seconds(15);  // (Discord not running: look again later)
                if (pipe.open()) pipe.send(kHandshake, "{\"v\":1,\"client_id\":\"" + esc(id) + "\"}");
            }
            std::this_thread::sleep_for(std::chrono::milliseconds(200));
            continue;
        }
        // what Discord says: READY, someone joining, someone asking to join
        for (int k = 0; k < 8 && pipe.isOpen(); k++) {
            uint32_t op;
            std::string js;
            bool got;
            if (!pipe.recv(op, js, got) || !got) break;
            if (op == kPing) pipe.send(kPong, js);
            else if (op == kClose) pipe.close();
            else if (op == kFrame) {
                const std::string evt = field(js, "evt");
                if (evt == "READY") {
                    ready = true;
                    cmd("\"cmd\":\"SUBSCRIBE\",\"evt\":\"ACTIVITY_JOIN\",\"args\":{}");
                    cmd("\"cmd\":\"SUBSCRIBE\",\"evt\":\"ACTIVITY_JOIN_REQUEST\",\"args\":{}");
                    std::printf("[discord] connected\n"), std::fflush(stdout);
                } else if (evt == "ACTIVITY_JOIN") {
                    const std::string code = field(js, "secret");
                    if (codeLike(code)) {
                        std::lock_guard lk(S().m);
                        if (S().enabled) S().join = code;
                        std::printf("[discord] join from Discord\n"), std::fflush(stdout);
                    }
                } else if (evt == "ACTIVITY_JOIN_REQUEST") {
                    // a friend pressed Ask to Join on this player's profile: let them in (hosting a
                    // room already means friends may join it)
                    const std::size_t u = js.find("\"user\"");
                    const std::string user = u == std::string::npos ? "" : field(js, "id", u);
                    if (!user.empty() && enabled) cmd("\"cmd\":\"SEND_ACTIVITY_JOIN_INVITE\",\"args\":{\"user_id\":\"" + esc(user) + "\"}");
                } else if (evt == "ERROR") {
                    std::printf("[discord] error: %s\n", field(js, "message").c_str()), std::fflush(stdout);
                }
            }
        }
        if (!pipe.isOpen()) continue;
        // the activity: when it changed, at most every 4 seconds (Discord takes 5 per 20 s)
        if (ready && now - lastSend >= std::chrono::seconds(4)) {
            const std::string pid = std::to_string(GetCurrentProcessId());
            if (!enabled) {
                if (sent != "-") cmd("\"cmd\":\"SET_ACTIVITY\",\"args\":{\"pid\":" + pid + "}"), sent = "-", lastSend = now;
            } else if (const std::string j = activityJson(want); j != sent && !want.details.empty()) {  // (none yet: nothing)
                cmd("\"cmd\":\"SET_ACTIVITY\",\"args\":{\"pid\":" + pid + ",\"activity\":" + j + "}");
                sent = j, lastSend = now;
                std::printf("[discord] status: %s | %s | %d/%d%s\n", want.details.c_str(), want.state.c_str(), want.partySize, want.partyMax,
                            j.find("\"secrets\"") != std::string::npos ? " | joinable" : ""), std::fflush(stdout);
            }
        }
        if (!enabled && sent == "-") pipe.close(), nextTry = now;  // (off: let go of Discord too)
        std::this_thread::sleep_for(std::chrono::milliseconds(100));
    }
}

}  // namespace

void start() {
    State& s = S();
    if (s.started || appId().empty()) return;
    s.started = true;
    if (!std::getenv("G2C_DISCORD_PIPE")) registerLaunch(appId());  // (not for a test copy)
    s.thread = std::thread([] { g2c::guarded("the Discord thread", [] { run(); }); });
}
void stop() {
    State& s = S();
    if (!s.started) return;
    s.quit = true;
    if (s.thread.joinable()) s.thread.join();
    s.started = false;
}
void setEnabled(bool on) {
    std::lock_guard lk(S().m);
    S().enabled = on;
    if (!on) S().join.clear();
}
void setActivity(const DiscordActivity& a) {
    std::lock_guard lk(S().m);
    S().want = a;
}
std::string takeJoin() {
    std::lock_guard lk(S().m);
    std::string c;
    c.swap(S().join);
    return c;
}

#else  // no Discord pipe on this platform yet

void start() {}
void stop() {}
void setEnabled(bool) {}
void setActivity(const DiscordActivity&) {}
std::string takeJoin() { return ""; }

#endif

}  // namespace g2c::discord
