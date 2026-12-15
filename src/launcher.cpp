#include "launcher.hpp"

#include "disc_image.hpp"
#include "dol.hpp"
#include "sha1.hpp"
#include "critical.hpp"

#include <algorithm>
#include <cstdio>
#include <fstream>
#include <system_error>
#include <vector>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#endif

namespace fs = std::filesystem;

namespace g2c {

std::string sha1_of_file(const fs::path& path) {
    std::vector<u8> bytes;
    if (!read_file(path.string(), bytes)) {
        return {};
    }
    return sha1_hex(bytes.data(), bytes.size());
}

GameDataImporter::GameDataImporter(fs::path gameDataDir) : mGameDataDir(std::move(gameDataDir)) {}

GameDataImporter::~GameDataImporter() {
    mQuit = true;  // stops a running DolphinTool
    if (mWorker.joinable()) {
        mWorker.join();
    }
}

bool GameDataImporter::hasValidGameData() const {
    const fs::path dol = mGameDataDir / "sys" / "main.dol";
    std::error_code ec;
    return fs::is_regular_file(dol, ec) && sha1_of_file(dol) == kExpectedDolSha1;
}

void GameDataImporter::start(const fs::path& extractedRoot) {
    if (busy()) {
        return;
    }
    if (mWorker.joinable()) {
        mWorker.join();
    }
    mDone = 0;
    mTotal = 0;
    mState = State::Verifying;
    {
        std::lock_guard<std::mutex> g(mMsgLock);
        mMessage = "Verifying main.dol...";
    }
    mWorker = std::thread([this, extractedRoot] { g2c::guarded("the game data import", [&] { run(extractedRoot); }); });
}

float GameDataImporter::progress() const {
    const auto total = mTotal.load();
    return total ? static_cast<float>(mDone.load()) / static_cast<float>(total) : 0.0f;
}

std::string GameDataImporter::message() const {
    std::lock_guard<std::mutex> g(mMsgLock);
    return mMessage;
}

void GameDataImporter::fail(const std::string& msg) {
    {
        std::lock_guard<std::mutex> g(mMsgLock);
        mMessage = msg;
    }
    mState = State::Failed;
}

#ifdef _WIN32
namespace {

constexpr const char* kNoDolphin =
    "This is an .iso or .wbfs disc, and Cosmic Co-op needs the Dolphin emulator to read it. Install Dolphin (free, dolphin-emu.org) "
    "and drop your game again. Already have Dolphin? Drop its folder here";
constexpr const char* kNotAGame = "That's Dolphin, not the game. Drop your game's .iso, .wbfs or .rvz file";
constexpr const char* kDolphinFailed =
    "Dolphin couldn't read this disc. Update Dolphin to the newest version and try again. If it still fails, the file may be damaged";

fs::path toolIn(const fs::path& dir) {
    std::error_code ec;
    const fs::path t = dir / "DolphinTool.exe";
    return !dir.empty() && fs::is_regular_file(t, ec) ? t : fs::path();
}

fs::path envPath(const wchar_t* name) {
    wchar_t b[MAX_PATH * 2];
    const DWORD n = GetEnvironmentVariableW(name, b, static_cast<DWORD>(sizeof(b) / sizeof(b[0])));
    return n && n < sizeof(b) / sizeof(b[0]) ? fs::path(std::wstring(b, n)) : fs::path();
}

// Where the player's Dolphin is, first hit wins. Nothing here reads or ships a key: DolphinTool does the decrypting.
fs::path findDolphinTool(const fs::path& disc, const fs::path& dropped) {
    std::error_code ec;
    if (const fs::path forced = envPath(L"G2C_DOLPHINTOOL"); !forced.empty()) {  // the only candidate; "none" means none
        return fs::is_regular_file(forced, ec) ? forced : fs::path();
    }
    if (!dropped.empty()) return dropped;
    const fs::path folder = disc.parent_path();  // the disc's folder, then its parent
    if (fs::path t = toolIn(folder); !t.empty()) return t;
    if (fs::path t = toolIn(folder.parent_path()); !t.empty()) return t;
    wchar_t exe[MAX_PATH];
    const DWORD en = GetModuleFileNameW(nullptr, exe, MAX_PATH);
    const fs::path exeDir = en ? fs::path(std::wstring(exe, en)).parent_path() : fs::path();
    const fs::path pf = envPath(L"ProgramFiles"), local = envPath(L"LOCALAPPDATA");
    std::vector<fs::path> spots = {exeDir / "Dolphin-x64", exeDir / "Dolphin"};
    if (!pf.empty()) spots.insert(spots.end(), {pf / "Dolphin", pf / "Dolphin-x64"});
    if (!local.empty()) spots.insert(spots.end(), {local / "Programs" / "Dolphin", local / "Programs" / "Dolphin-x64"});
    for (const fs::path& d : spots) {
        if (fs::path t = toolIn(d); !t.empty()) return t;
    }
    // Windows remembers the full path of every program the player ran, so a portable Dolphin shows up here.
    HKEY key = nullptr;
    if (RegOpenKeyExW(HKEY_CURRENT_USER, L"Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache", 0, KEY_READ, &key) == ERROR_SUCCESS) {
        static const std::wstring kSuffix = L"\\Dolphin.exe.FriendlyAppName";
        fs::path found;
        for (DWORD i = 0; found.empty(); i++) {
            wchar_t name[1024];
            DWORD n = 1024;
            if (RegEnumValueW(key, i, name, &n, nullptr, nullptr, nullptr, nullptr) != ERROR_SUCCESS) break;
            const std::wstring s(name, n);
            if (s.size() > kSuffix.size() && _wcsicmp(s.c_str() + s.size() - kSuffix.size(), kSuffix.c_str()) == 0) {
                found = toolIn(fs::path(s.substr(0, s.size() - kSuffix.size())));
            }
        }
        RegCloseKey(key);
        if (!found.empty()) return found;
    }
    wchar_t sp[MAX_PATH];
    if (const DWORD n = SearchPathW(nullptr, L"DolphinTool.exe", nullptr, MAX_PATH, sp, nullptr); n && n < MAX_PATH) return fs::path(std::wstring(sp, n));
    return {};
}

// A command-line argument, quoted the way CommandLineToArgvW reads it back.
std::wstring quoted(const std::wstring& s) {
    std::wstring q = L"\"";
    std::size_t slashes = 0;
    for (const wchar_t c : s) {
        if (c == L'\\') {
            slashes++;
            q += c;
            continue;
        }
        if (c == L'"') q += std::wstring(slashes + 1, L'\\');  // the backslashes before a quote double, and the quote is escaped
        slashes = 0;
        q += c;
    }
    return q + std::wstring(slashes, L'\\') + L"\"";  // backslashes before the closing quote double too
}

bool isName(const fs::path& p, const wchar_t* name) { return _wcsicmp(p.filename().c_str(), name) == 0; }

}  // namespace
#endif

bool GameDataImporter::viaDolphin(fs::path& root, fs::path& tmp) {
#ifndef _WIN32
    (void)root;
    (void)tmp;
    return true;
#else
    std::error_code ec;
    // Dolphin itself dropped (its folder, or Dolphin.exe / DolphinTool.exe): remember it and go on with the disc that was waiting.
    {
        fs::path tool;
        if (fs::is_directory(root, ec)) {
            if (!fs::is_regular_file(root / "sys" / "main.dol", ec)) tool = toolIn(root);
        } else if (isName(root, L"Dolphin.exe") || isName(root, L"DolphinTool.exe")) {
            tool = toolIn(root.parent_path());
        }
        if (!tool.empty()) {
            mDolphinTool = tool;
            if (mPendingDisc.empty()) {
                fail(kNotAGame);
                return false;
            }
            root = mPendingDisc;
            mPendingDisc.clear();
        }
    }
    if (!fs::is_regular_file(root, ec) || encryptedDiscId(root) != "SB4E01") return true;  // other IDs, RVZ and junk: import()'s messages

    const fs::path disc = root;
    const fs::path tool = findDolphinTool(disc, mDolphinTool);
    if (tool.empty()) {
        mPendingDisc = disc;
        fail(kNoDolphin);
        return false;
    }
    const fs::path base = mGameDataDir.parent_path();
    const std::uintmax_t freeBytes = fs::space(base, ec).available;
    if (!ec && freeBytes < (3ull << 30)) {
        const std::string drive = base.root_name().string();
        fail("Not enough free space. This needs about 3 GB on drive " + (drive.empty() ? std::string("here") : drive) + " and only " +
             std::to_string(freeBytes >> 30) + " GB is free");
        return false;
    }

    tmp = base / "game_data.dolphin_tmp";
    fs::remove_all(tmp, ec);
    mState = State::Converting;
    {
        std::lock_guard<std::mutex> g(mMsgLock);
        mMessage = "Reading your disc with Dolphin...";
    }
    const fs::path log = fs::path(tmp.native() + L".log");
    SECURITY_ATTRIBUTES sa{sizeof(sa), nullptr, TRUE};  // inheritable, so DolphinTool's output lands in the log
    HANDLE hLog = CreateFileW(log.c_str(), GENERIC_WRITE, FILE_SHARE_READ, &sa, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdOutput = si.hStdError = hLog;
    si.hStdInput = INVALID_HANDLE_VALUE;
    PROCESS_INFORMATION pi{};
    // -g: the DATA partition only; -q: no questions
    std::wstring cmd = quoted(tool.wstring()) + L" extract -i " + quoted(disc.wstring()) + L" -o " + quoted(tmp.wstring()) + L" -g -q";
    const BOOL started = CreateProcessW(nullptr, cmd.data(), nullptr, nullptr, TRUE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi);
    if (hLog != INVALID_HANDLE_VALUE) CloseHandle(hLog);
    DWORD code = 1;
    if (started) {
        CloseHandle(pi.hThread);
        while (WaitForSingleObject(pi.hProcess, 200) == WAIT_TIMEOUT) {
            if (mQuit) {
                TerminateProcess(pi.hProcess, 1);
                WaitForSingleObject(pi.hProcess, 2000);
                CloseHandle(pi.hProcess);
                return false;
            }
        }
        GetExitCodeProcess(pi.hProcess, &code);
        CloseHandle(pi.hProcess);
    }
    const bool ok = started && code == 0 && (fs::is_regular_file(tmp / "sys" / "main.dol", ec) || fs::is_regular_file(tmp / "DATA" / "sys" / "main.dol", ec));
    if (!ok) {
        std::ifstream in(log, std::ios::binary | std::ios::ate);
        if (in) {
            const std::streamoff n = std::min<std::streamoff>(in.tellg(), 2000);
            std::string text(static_cast<std::size_t>(n), '\0');
            in.seekg(-n, std::ios::end);
            in.read(text.data(), n);
            g2c::logCritical("the game data import", std::string("DolphinTool ") + (started ? "failed" : "did not start") + " (exit " + std::to_string(code) + "): " + text);
        }
    }
    fs::remove(log, ec);
    if (!ok) {
        fail(kDolphinFailed);
        return false;
    }
    root = tmp;
    return true;
#endif
}

void GameDataImporter::run(fs::path root) {
    fs::path tmp;
    if (viaDolphin(root, tmp)) import(root);
    std::error_code ec;
    if (!tmp.empty()) fs::remove_all(tmp, ec);
}

void GameDataImporter::import(fs::path root) {
    std::error_code ec;
    // An RVZ disc image: extract it directly into the game data folder.
    if (fs::is_regular_file(root, ec)) {
        mState = State::Copying;
        std::string err;
        const auto progress = [this](std::size_t done, std::size_t total, const std::string& name) {
            mDone = done;
            mTotal = total;
            if ((done & 63) == 0) {
                std::lock_guard<std::mutex> g(mMsgLock);
                mMessage = "Extracting " + name;
            }
        };
        if (!extractRvz(root, mGameDataDir, "SB4E01", kExpectedDolSha1, progress, err)) {
            fail(err);
            return;
        }
        {
            std::lock_guard<std::mutex> g(mMsgLock);
            mMessage = "Extracted " + std::to_string(mDone.load()) + " files.";
        }
        mState = State::Done;
        return;
    }
    // Accept either the extraction root or its parent "DATA" partition folder layout.
    if (!fs::is_regular_file(root / "sys" / "main.dol", ec) && fs::is_regular_file(root / "DATA" / "sys" / "main.dol", ec)) {
        root /= "DATA";
    }
    const fs::path dol = root / "sys" / "main.dol";
    if (!fs::is_regular_file(dol, ec)) {
        fail("No sys/main.dol in that folder. Use Dolphin: right-click the game > Properties > Filesystem > "
             "right-click the disc > Extract Entire Disc, then select the output folder.");
        return;
    }
    const std::string hash = sha1_of_file(dol);
    if (hash != kExpectedDolSha1) {
        // sys/boot.bin starts with the disc ID: name the version when it is another region's.
        char id[6] = {};
        std::ifstream boot(root / "sys" / "boot.bin", std::ios::binary);
        const std::string discId = boot.read(id, 6) ? std::string(id, 6) : std::string();
        const std::string wrong = wrongVersionMessage(discId);
        fail(!wrong.empty() ? wrong
             : "main.dol does not match Super Mario Galaxy 2 (SB4E01, USA)" + (discId.empty() ? std::string() : " (this folder is " + describeDiscId(discId) + ")") +
                   ". SHA-1: " + hash);
        return;
    }
    if (!fs::is_directory(root / "files", ec)) {
        fail("Found a valid main.dol but no files/ folder next to sys/. Re-extract the entire disc.");
        return;
    }

    std::vector<fs::path> todo;
    for (const char* top : {"sys", "files"}) {
        for (auto it = fs::recursive_directory_iterator(root / top, ec); !ec && it != fs::recursive_directory_iterator(); it.increment(ec)) {
            if (it->is_regular_file(ec)) {
                todo.push_back(it->path());
            }
        }
        if (ec) {
            fail("Could not read " + (root / top).string() + ": " + ec.message());
            return;
        }
    }
    mTotal = todo.size();
    mState = State::Copying;
    for (const fs::path& src : todo) {
        const fs::path rel = fs::relative(src, root, ec);
        const fs::path dst = mGameDataDir / rel;
        fs::create_directories(dst.parent_path(), ec);
        if (!fs::copy_file(src, dst, fs::copy_options::overwrite_existing, ec)) {
            fail("Copy failed for " + rel.string() + ": " + ec.message());
            return;
        }
        mDone++;
        if ((mDone & 63) == 0) {
            std::lock_guard<std::mutex> g(mMsgLock);
            mMessage = "Copying " + rel.string();
        }
    }
    {
        std::lock_guard<std::mutex> g(mMsgLock);
        mMessage = "Imported " + std::to_string(todo.size()) + " files.";
    }
    mState = State::Done;
}

}  // namespace g2c
