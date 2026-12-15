#include "updater.hpp"

#include "build_info.hpp"
#include "critical.hpp"

#include <algorithm>
#include <cctype>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <functional>
#include <mutex>
#include <string>
#include <system_error>
#include <thread>
#include <vector>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#include <winhttp.h>
#include <bcrypt.h>
#endif

namespace fs = std::filesystem;

namespace g2c {

#ifndef _WIN32

void updateCleanup(const fs::path&) {}
void updateCheck() {}
void updateInstall(const fs::path&) {}
UpdateStatus updateStatus() { return {}; }
std::string updatePageUrl() { return {}; }
bool updateRelaunch() { return false; }
int updateSelftest(const fs::path&) { return 1; }
void roomServersInit(const fs::path&, bool) {}
std::string roomServersFetched() { return {}; }

#else

namespace {

#ifdef G2C_UPDATE_REPO
constexpr const char* kRepo = G2C_UPDATE_REPO;
#else
constexpr const char* kRepo = "";
#endif

std::mutex gLock;
UpdateStatus gStatus;
std::string gAssetUrl, gAssetSha;  // the release found by the last check
unsigned long long gAssetSize = 0;
std::string gTestUrl;              // G2C_UPDATE_URL, read once
bool gRoomTest = false;            // G2C_ROOM_SERVERS_URL is set
std::mutex gRoomLock;
std::string gRoomList;             // the room-server list, "host:port,host:port"

void setState(UpdateStatus::State s, float progress = 0) {
    std::lock_guard<std::mutex> g(gLock);
    gStatus.state = s;
    gStatus.progress = progress;
}

void say(const char* what, const std::string& detail = {}) { std::fprintf(stderr, "[update] %s%s%s\n", what, detail.empty() ? "" : ": ", detail.c_str()); }

std::wstring widen(const std::string& s) {
    if (s.empty()) return {};
    const int n = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    std::wstring w(static_cast<std::size_t>(n), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), w.data(), n);
    return w;
}

std::string narrow(const std::wstring& w) {
    if (w.empty()) return {};
    const int n = WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), nullptr, 0, nullptr, nullptr);
    std::string s(static_cast<std::size_t>(n), '\0');
    WideCharToMultiByte(CP_UTF8, 0, w.data(), static_cast<int>(w.size()), s.data(), n, nullptr, nullptr);
    return s;
}

// Only GitHub (https) is trusted with an update; a test can add a local server with G2C_UPDATE_URL
// (or G2C_ROOM_SERVERS_URL for the room-server list).
bool allowedHost(const std::string& host, bool https) {
    const std::string tail = ".githubusercontent.com";
    if (https && (host == "api.github.com" || host == "github.com" || (host.size() > tail.size() && host.compare(host.size() - tail.size(), tail.size(), tail) == 0))) return true;
    return (!gTestUrl.empty() || gRoomTest) && !https && host == "127.0.0.1";
}

struct Handle {
    HINTERNET h = nullptr;
    explicit Handle(HINTERNET x = nullptr) : h(x) {}
    ~Handle() {
        if (h) WinHttpCloseHandle(h);
    }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
};

struct Url {
    std::string host;
    std::wstring path;
    INTERNET_PORT port = 0;
    bool https = false;
};

bool crack(const std::wstring& w, Url& u) {
    wchar_t host[256], path[2048], extra[2048];
    URL_COMPONENTSW uc{};
    uc.dwStructSize = sizeof(uc);
    uc.lpszHostName = host;
    uc.dwHostNameLength = 256;
    uc.lpszUrlPath = path;
    uc.dwUrlPathLength = 2048;
    uc.lpszExtraInfo = extra;
    uc.dwExtraInfoLength = 2048;
    if (!WinHttpCrackUrl(w.c_str(), 0, 0, &uc)) return false;
    if (uc.nScheme != INTERNET_SCHEME_HTTPS && uc.nScheme != INTERNET_SCHEME_HTTP) return false;
    u.host = narrow(std::wstring(host, uc.dwHostNameLength));
    u.path = std::wstring(path, uc.dwUrlPathLength) + std::wstring(extra, uc.dwExtraInfoLength);
    u.port = uc.nPort;
    u.https = uc.nScheme == INTERNET_SCHEME_HTTPS;
    return true;
}

// GET, the body streamed to `sink` (return false to stop). totalMs bounds the whole transfer.
bool httpGet(const std::string& url, const wchar_t* accept, unsigned totalMs, const std::function<bool(const char*, std::size_t)>& sink, std::string& err) {
    Url u;
    if (!crack(widen(url), u) || !allowedHost(u.host, u.https)) {
        err = "address not allowed: " + url;
        return false;
    }
    const std::wstring ua = widen(std::string("CosmicCoop/") + G2C_VERSION);
    Handle ses(WinHttpOpen(ua.c_str(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0));
    if (!ses.h) ses.h = WinHttpOpen(ua.c_str(), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
    if (!ses.h) {
        err = "WinHttpOpen failed";
        return false;
    }
    WinHttpSetTimeouts(ses.h, 5000, 5000, 5000, 5000);
    Handle con(WinHttpConnect(ses.h, widen(u.host).c_str(), u.port, 0));
    if (!con.h) {
        err = "connect failed";
        return false;
    }
    Handle req(WinHttpOpenRequest(con.h, L"GET", u.path.c_str(), nullptr, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES, u.https ? WINHTTP_FLAG_SECURE : 0));
    if (!req.h) {
        err = "request failed";
        return false;
    }
    const std::wstring hdr = std::wstring(L"Accept: ") + accept;
    if (!WinHttpSendRequest(req.h, hdr.c_str(), static_cast<DWORD>(-1), WINHTTP_NO_REQUEST_DATA, 0, 0, 0) || !WinHttpReceiveResponse(req.h, nullptr)) {
        err = "no response (error " + std::to_string(GetLastError()) + ")";
        return false;
    }
    DWORD status = 0, sz = sizeof(status);
    WinHttpQueryHeaders(req.h, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &sz, WINHTTP_NO_HEADER_INDEX);
    if (status != 200) {
        err = "HTTP " + std::to_string(status);
        return false;
    }
    // After any redirects: still GitHub?
    wchar_t finalUrl[2048];
    DWORD fl = sizeof(finalUrl);
    Url f;
    if (!WinHttpQueryOption(req.h, WINHTTP_OPTION_URL, finalUrl, &fl) || !crack(finalUrl, f) || !allowedHost(f.host, f.https)) {
        err = "redirected somewhere else";
        return false;
    }
    const ULONGLONG deadline = GetTickCount64() + totalMs;
    std::vector<char> buf(64 * 1024);
    for (;;) {
        if (GetTickCount64() > deadline) {
            err = "timed out";
            return false;
        }
        DWORD got = 0;
        if (!WinHttpReadData(req.h, buf.data(), static_cast<DWORD>(buf.size()), &got)) {
            err = "read failed (error " + std::to_string(GetLastError()) + ")";
            return false;
        }
        if (got == 0) return true;
        if (!sink(buf.data(), got)) {
            err = "stopped";
            return false;
        }
    }
}

struct Sha256 {
    BCRYPT_ALG_HANDLE alg = nullptr;
    BCRYPT_HASH_HANDLE hash = nullptr;
    Sha256() {
        if (BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) != 0) alg = nullptr;
        if (alg && BCryptCreateHash(alg, &hash, nullptr, 0, nullptr, 0, 0) != 0) hash = nullptr;
    }
    ~Sha256() {
        if (hash) BCryptDestroyHash(hash);
        if (alg) BCryptCloseAlgorithmProvider(alg, 0);
    }
    Sha256(const Sha256&) = delete;
    Sha256& operator=(const Sha256&) = delete;
    bool ok() const { return hash != nullptr; }
    void add(const void* p, std::size_t n) { BCryptHashData(hash, static_cast<PUCHAR>(const_cast<void*>(p)), static_cast<ULONG>(n), 0); }
    std::string hex() {
        UCHAR d[32] = {};
        BCryptFinishHash(hash, d, 32, 0);
        static const char* kHex = "0123456789abcdef";
        std::string s;
        for (const UCHAR c : d) s += {kHex[c >> 4], kHex[c & 15]};
        return s;
    }
};

// ---- a tiny JSON reader: just enough for the release listing

// Position just after `"key":` (and spaces), or npos.
std::size_t findKey(const std::string& j, const char* key, std::size_t from = 0, std::size_t to = std::string::npos) {
    const std::string k = std::string("\"") + key + "\"";
    for (std::size_t p = j.find(k, from); p != std::string::npos && p < to; p = j.find(k, p + 1)) {
        std::size_t q = p + k.size();
        while (q < j.size() && (j[q] == ' ' || j[q] == '\n' || j[q] == '\r' || j[q] == '\t')) q++;
        if (q >= j.size() || j[q] != ':') continue;
        q++;
        while (q < j.size() && (j[q] == ' ' || j[q] == '\n' || j[q] == '\r' || j[q] == '\t')) q++;
        return q;
    }
    return std::string::npos;
}

// The string value at `p` (a quote), unescaped for \" \/ \\ ; `end` is just past it.
std::string readString(const std::string& j, std::size_t p, std::size_t* end = nullptr) {
    std::string s;
    if (p >= j.size() || j[p] != '"') return s;
    for (p++; p < j.size() && j[p] != '"'; p++) {
        if (j[p] == '\\' && p + 1 < j.size()) {
            p++;
            s += j[p] == 'n' ? '\n' : j[p] == 't' ? '\t' : j[p];
        } else {
            s += j[p];
        }
    }
    if (end) *end = p + 1;
    return s;
}

unsigned long long readNumber(const std::string& j, std::size_t p) { return p < j.size() ? std::strtoull(j.c_str() + p, nullptr, 10) : 0; }

struct Asset {
    std::string url, name, sha256;
    unsigned long long size = 0;
};

// Every asset, in the listing's order. GitHub writes an asset's size and digest before its
// browser_download_url, so each is read from the span between the previous asset's URL and this one's;
// if that order ever changes, the size check on the download fails safe.
std::vector<Asset> parseAssets(const std::string& j) {
    std::vector<Asset> out;
    std::size_t prev = findKey(j, "assets");
    if (prev == std::string::npos) return out;
    for (;;) {
        const std::size_t at = findKey(j, "browser_download_url", prev);
        if (at == std::string::npos) break;
        std::size_t end = at;
        Asset a;
        a.url = readString(j, at, &end);
        const std::size_t keyStart = j.rfind("\"browser_download_url\"", at);
        a.name = a.url.substr(a.url.rfind('/') + 1);
        if (const std::size_t s = findKey(j, "size", prev, keyStart); s != std::string::npos) a.size = readNumber(j, s);
        if (const std::size_t d = findKey(j, "digest", prev, keyStart); d != std::string::npos) {
            const std::string dg = readString(j, d);
            if (dg.rfind("sha256:", 0) == 0) a.sha256 = dg.substr(7);
        }
        out.push_back(a);
        prev = end;
    }
    return out;
}

bool isGameZip(const std::string& name) {
    return name.size() > 17 && name.rfind("Galaxy2Coop-v", 0) == 0 && name.compare(name.size() - 4, 4, ".zip") == 0;
}

bool parseVersion(std::string s, unsigned v[3]) {
    if (!s.empty() && (s[0] == 'v' || s[0] == 'V')) s.erase(0, 1);
    return std::sscanf(s.c_str(), "%u.%u.%u", &v[0], &v[1], &v[2]) == 3;
}

std::string releaseUrl() {
    if (!gTestUrl.empty()) return gTestUrl;
    return std::string("https://api.github.com/repos/") + kRepo + "/releases/latest";
}

void initTestUrl() {
    static std::once_flag once;
    std::call_once(once, [] {
        if (const char* e = std::getenv("G2C_UPDATE_URL")) gTestUrl = e;
    });
}

bool enabled() {
    initTestUrl();
    return kRepo[0] || !gTestUrl.empty();
}

// A failed check is not worth a word to the player: it stays quiet.
void checkNow() {
    if (!enabled()) return;
    setState(UpdateStatus::Checking);
    std::string body, err;
    if (!httpGet(releaseUrl(), L"application/vnd.github+json", 10000, [&](const char* p, std::size_t n) {
            body.append(p, n);
            return body.size() < (4u << 20);
        }, err)) {
        say("check failed", err);
        setState(UpdateStatus::UpToDate);
        return;
    }
    unsigned theirs[3], mine[3];
    const std::size_t t = findKey(body, "tag_name");
    const std::string tag = t == std::string::npos ? std::string() : readString(body, t);
    if (!parseVersion(tag, theirs) || !parseVersion(G2C_VERSION, mine)) {
        say("unreadable version", tag);
        setState(UpdateStatus::UpToDate);
        return;
    }
    const bool newer = std::lexicographical_compare(mine, mine + 3, theirs, theirs + 3);
    if (!newer) {
        say("up to date", tag);
        setState(UpdateStatus::UpToDate);
        return;
    }
    for (const Asset& a : parseAssets(body)) {
        if (!isGameZip(a.name)) continue;
        {
            std::lock_guard<std::mutex> g(gLock);
            gAssetUrl = a.url;
            gAssetSha = a.sha256;
            gAssetSize = a.size;
            gStatus.version = std::to_string(theirs[0]) + "." + std::to_string(theirs[1]) + "." + std::to_string(theirs[2]);
            gStatus.state = UpdateStatus::Available;
            gStatus.progress = 0;
        }
        say("available", tag);
        return;
    }
    say("no game zip in release", tag);
    setState(UpdateStatus::UpToDate);
}

// Quoted for CreateProcess; none of these paths hold a quote or end in a backslash.
std::wstring q(const fs::path& p) { return L"\"" + p.wstring() + L"\""; }

bool runHidden(const std::wstring& exe, std::wstring cmd, DWORD& code) {
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    if (!CreateProcessW(exe.c_str(), cmd.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    WaitForSingleObject(pi.hProcess, INFINITE);
    code = 1;
    GetExitCodeProcess(pi.hProcess, &code);
    CloseHandle(pi.hProcess);
    return true;
}

bool isKept(const fs::path& rel) {
    const std::string first = rel.begin() == rel.end() ? std::string() : rel.begin()->string();
    return first == "game_data" || first == "saves" || first == "crash_reports";
}

struct Renamed {
    fs::path from, to;  // the old file, now at `to` (<name>.old)
};

// Moves one file into place; one in use (the running exe) is renamed to <name>.old first.
bool place(const fs::path& src, const fs::path& dst, std::vector<Renamed>& renamed) {
    std::error_code ec;
    fs::create_directories(dst.parent_path(), ec);
    const DWORD flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_COPY_ALLOWED;
    if (MoveFileExW(src.c_str(), dst.c_str(), flags)) return true;
    const fs::path old = fs::path(dst.native() + L".old");
    fs::remove(old, ec);
    if (!MoveFileExW(dst.c_str(), old.c_str(), MOVEFILE_REPLACE_EXISTING)) return false;
    renamed.push_back({dst, old});
    say("in use, kept as", narrow(old.wstring()));
    if (MoveFileExW(src.c_str(), dst.c_str(), flags)) return true;
    return false;
}

void rollback(const std::vector<Renamed>& renamed) {
    for (const Renamed& r : renamed) MoveFileExW(r.to.c_str(), r.from.c_str(), MOVEFILE_REPLACE_EXISTING);
}

void installNow(const fs::path& exeDir) {
    std::string url, want;
    unsigned long long size;
    {
        std::lock_guard<std::mutex> g(gLock);
        url = gAssetUrl;
        want = gAssetSha;
        size = gAssetSize;
    }
    std::error_code ec;
    const fs::path tmp = exeDir / "update_tmp";
    fs::remove_all(tmp, ec);
    fs::create_directories(tmp, ec);
    if (ec || !fs::is_directory(tmp, ec)) {
        say("this folder is not writable", ec.message());
        setState(UpdateStatus::NotWritable);
        return;
    }
    wchar_t t[MAX_PATH];
    const DWORD tn = GetTempPathW(MAX_PATH, t);
    const fs::path zip = fs::path(std::wstring(t, tn)) / "Galaxy2Coop-update.zip";
    const auto fail = [&](const std::string& why) {
        say("install failed", why);
        std::error_code e;
        fs::remove_all(tmp, e);
        fs::remove(zip, e);
        setState(UpdateStatus::Failed);
    };

    // 1. download, hashing as it goes
    setState(UpdateStatus::Downloading);
    Sha256 sha;
    unsigned long long bytes = 0;
    std::string err;
    {
        std::ofstream out(zip, std::ios::binary | std::ios::trunc);
        if (!out || !sha.ok()) return fail("cannot write " + zip.string());
        const bool ok = httpGet(url, L"application/octet-stream", 10 * 60 * 1000, [&](const char* p, std::size_t n) {
            bytes += n;
            if (size && bytes > size) return false;  // more than GitHub said it is
            sha.add(p, n);
            out.write(p, static_cast<std::streamsize>(n));
            setState(UpdateStatus::Downloading, size ? static_cast<float>(bytes) / static_cast<float>(size) : 0.0f);
            return true;
        }, err);
        out.close();
        if (!ok) return fail("download: " + err);
    }
    // 2. is it what GitHub listed
    if (bytes != size) return fail("size " + std::to_string(bytes) + " is not the listed " + std::to_string(size));
    const std::string got = sha.hex();
    if (!want.empty()) {
        for (char& c : want) c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
        if (got != want) return fail("SHA-256 mismatch");
    } else {
        say("no digest listed, size only");
    }

    // 3. unpack with Windows' own tar (by absolute path, never PATH)
    setState(UpdateStatus::Installing);
    wchar_t sysdir[MAX_PATH];
    const UINT sn = GetSystemDirectoryW(sysdir, MAX_PATH);
    const fs::path tar = fs::path(std::wstring(sysdir, sn)) / "tar.exe";
    DWORD code = 1;
    if (!runHidden(tar.wstring(), q(tar) + L" -xf " + q(zip) + L" -C " + q(tmp), code) || code != 0) return fail("tar.exe could not unpack it");
    const fs::path root = tmp / "Galaxy2Coop";
    if (!fs::is_regular_file(root / "Galaxy2Coop.exe", ec)) return fail("no Galaxy2Coop/Galaxy2Coop.exe in the zip");

    // 4. move it over the install: the exe and dxcompiler.dll first (the ones that can fail), the rest after
    std::vector<fs::path> rest;
    for (auto it = fs::recursive_directory_iterator(root, ec); !ec && it != fs::recursive_directory_iterator(); it.increment(ec)) {
        if (!it->is_regular_file(ec)) continue;
        const fs::path rel = fs::relative(it->path(), root, ec);
        if (isKept(rel) || rel == "Galaxy2Coop.exe" || rel == "dxcompiler.dll") continue;
        rest.push_back(rel);
    }
    std::vector<Renamed> renamed;
    for (const char* first : {"Galaxy2Coop.exe", "dxcompiler.dll"}) {
        if (!fs::is_regular_file(root / first, ec)) continue;
        if (!place(root / first, exeDir / first, renamed)) {
            rollback(renamed);
            return fail(std::string("could not replace ") + first);
        }
    }
    for (const fs::path& rel : rest) {
        if (!place(root / rel, exeDir / rel, renamed)) say("could not replace", rel.string());
    }
    fs::remove_all(tmp, ec);
    fs::remove(zip, ec);
    say("installed, restart to finish");
    setState(UpdateStatus::Restart);
}

const char* stateName(UpdateStatus::State s) {
    static const char* n[] = {"Off", "Checking", "UpToDate", "Available", "Downloading", "Installing", "Restart", "Failed", "NotWritable"};
    return n[s];
}

}  // namespace

void updateCleanup(const fs::path& exeDir) {
    std::error_code ec;
    fs::remove_all(exeDir / "update_tmp", ec);
    for (const fs::path& dir : {exeDir, exeDir / "Room Server"}) {
        for (auto it = fs::directory_iterator(dir, ec); !ec && it != fs::directory_iterator(); it.increment(ec)) {
            std::error_code e;
            if (it->is_regular_file(e) && it->path().extension() == ".old") fs::remove(it->path(), e);
        }
        ec.clear();
    }
}

void updateCheck() {
    if (!enabled()) return;
    std::thread([] { g2c::guarded("the update check", [] { checkNow(); }); }).detach();
}

void updateInstall(const fs::path& exeDir) {
    {
        std::lock_guard<std::mutex> g(gLock);
        if (gStatus.state != UpdateStatus::Available) return;
        gStatus.state = UpdateStatus::Downloading;
        gStatus.progress = 0;
    }
    std::thread([exeDir] { g2c::guarded("the update install", [&] { installNow(exeDir); }); }).detach();
}

UpdateStatus updateStatus() {
    std::lock_guard<std::mutex> g(gLock);
    return gStatus;
}

std::string updatePageUrl() { return kRepo[0] ? std::string("https://github.com/") + kRepo + "/releases/latest" : std::string(); }

bool updateRelaunch() {
    wchar_t exe[MAX_PATH];
    const DWORD n = GetModuleFileNameW(nullptr, exe, MAX_PATH);
    if (!n || n >= MAX_PATH) return false;
    std::wstring cmd = GetCommandLineW();
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    PROCESS_INFORMATION pi{};
    say("relaunching");
    if (!CreateProcessW(exe, cmd.data(), nullptr, nullptr, FALSE, 0, nullptr, nullptr, &si, &pi)) return false;
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return true;
}

// At most 4 lines of host:port (blank lines and # comment lines skipped), joined with commas. One
// line that isn't host:port rejects the whole file ("").
std::string parseRoomServers(const std::string& text) {
    std::string out;
    int count = 0;
    std::size_t at = 0;
    while (at < text.size()) {
        std::size_t end = text.find('\n', at);
        if (end == std::string::npos) end = text.size();
        std::string line = text.substr(at, end - at);
        at = end + 1;
        while (!line.empty() && std::isspace(static_cast<unsigned char>(line.back()))) line.pop_back();
        while (!line.empty() && std::isspace(static_cast<unsigned char>(line.front()))) line.erase(0, 1);
        if (line.empty() || line[0] == '#') continue;
        const std::size_t colon = line.find(':');
        if (colon == std::string::npos || colon < 1 || colon > 63 || line.size() - colon - 1 < 1 || line.size() - colon - 1 > 5) return {};
        for (std::size_t i = 0; i < line.size(); i++) {
            const unsigned char c = static_cast<unsigned char>(line[i]);
            if (i < colon ? !(std::isalnum(c) || c == '.' || c == '-') : i > colon && !std::isdigit(c)) return {};
        }
        const int port = std::atoi(line.c_str() + colon + 1);
        if (port < 1 || port > 65535) return {};
        if (count++ < 4) out += (out.empty() ? "" : ",") + line;
    }
    return out;
}

void setRoomList(const std::string& list) {
    std::lock_guard<std::mutex> g(gRoomLock);
    gRoomList = list;
}

void roomServersFetch(const fs::path& cacheFile, const std::string& url) {
    std::string body, err;
    const bool ok = httpGet(url, L"text/plain", 5000, [&](const char* p, std::size_t n) { return body.size() + n <= 4096 && (body.append(p, n), true); }, err);
    const std::string list = ok ? parseRoomServers(body) : std::string();
    if (list.empty()) return say("room servers not updated", ok ? "unusable file" : err);
    setRoomList(list);
    std::error_code ec;
    fs::create_directories(cacheFile.parent_path(), ec);
    std::ofstream(cacheFile, std::ios::binary | std::ios::trunc) << body;
    say("room servers", list);
}

int updateSelftest(const fs::path& dir) {
    if (!enabled()) {
        std::printf("update: no repository and no G2C_UPDATE_URL\n");
        return 1;
    }
    std::printf("update: this is v%s, checking %s\n", G2C_VERSION, releaseUrl().c_str());
    checkNow();
    UpdateStatus s = updateStatus();
    std::printf("update: after the check: %s %s\n", stateName(s.state), s.version.c_str());
    if (s.state != UpdateStatus::Available) return 1;
    installNow(dir);
    s = updateStatus();
    std::printf("update: after the install: %s\n", stateName(s.state));
    return s.state == UpdateStatus::Restart ? 0 : 1;
}

void roomServersInit(const fs::path& cacheFile, bool wait) {
    std::ifstream in(cacheFile, std::ios::binary);
    std::string cached(4097, '\0');
    cached.resize(static_cast<std::size_t>(in.read(cached.data(), 4097).gcount()));
    if (cached.size() <= 4096) setRoomList(parseRoomServers(cached));
    std::string url;
    if (const char* e = std::getenv("G2C_ROOM_SERVERS_URL")) url = e, gRoomTest = true;
    else if (kRepo[0]) url = std::string("https://raw.githubusercontent.com/") + kRepo + "/main/room_servers.txt";
    if (url.empty()) return;
    std::thread t(roomServersFetch, cacheFile, url);
    if (wait) t.join();
    else t.detach();
}

std::string roomServersFetched() {
    std::lock_guard<std::mutex> g(gRoomLock);
    return gRoomList;
}

#endif

}  // namespace g2c
