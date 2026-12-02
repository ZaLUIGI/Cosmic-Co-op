#include "ios.hpp"

#include "disc_patch.hpp"

#include <algorithm>
#include <cstdio>
#include <fstream>
#include <system_error>
#include <vector>

namespace fs = std::filesystem;

namespace g2c {

namespace {

constexpr s32 IPC_EINVAL = -4;
constexpr s32 FS_ENOENT = -106;
constexpr s32 FS_EEXIST = -105;

std::string hex(u32 v) {
    char b[16];
    std::snprintf(b, sizeof(b), "0x%X", v);
    return b;
}

std::string readCString(WiiMemory& m, u32 addr, std::size_t max = 256) {
    std::string s;
    for (std::size_t i = 0; i < max; i++) {
        const char ch = static_cast<char>(m.read8(addr + static_cast<u32>(i)));
        if (!ch) {
            break;
        }
        s.push_back(ch);
    }
    return s;
}

// Guest pointers inside IPC requests are physical; view them through the cached mapping.
u32 virt(u32 p) { return p == 0 ? 0 : (p | 0x80000000u); }

// ---------------------------------------------------------------- NAND files
class NandFile : public IosDevice {
public:
    NandFile(Ios& ios, std::string path, fs::path host, u32 mode) : IosDevice(ios, std::move(path)), mHost(std::move(host)) {
        auto m = std::ios::binary | std::ios::in;
        if (mode & 2) {
            m |= std::ios::out;
        }
        mFile.open(mHost, m);
    }
    ~NandFile() override {
        mFile.close();
        if (mWritten && ios.fileWritten) ios.fileWritten(mHost);
    }
    bool ok() const { return mFile.is_open(); }
    s32 read(u32 buf, u32 len) override {
        std::vector<char> tmp(len);
        mFile.clear();
        mFile.seekg(mPos);
        mFile.read(tmp.data(), len);
        const auto n = static_cast<u32>(mFile.gcount());
        ios.mem.copy_in(virt(buf), tmp.data(), n);
        mPos += n;
        return static_cast<s32>(n);
    }
    s32 write(u32 buf, u32 len) override {
        std::vector<char> tmp(len);
        ios.mem.copy_out(tmp.data(), virt(buf), len);
        mFile.clear();
        mFile.seekp(mPos);
        mFile.write(tmp.data(), len);
        mFile.flush();
        mWritten = true;
        mPos += len;
        return static_cast<s32>(len);
    }
    s32 seek(s32 off, u32 whence) override {
        std::error_code ec;
        const s64 size = static_cast<s64>(fs::file_size(mHost, ec));
        const s64 base = whence == 0 ? 0 : whence == 1 ? mPos : size;
        mPos = base + off;
        return static_cast<s32>(mPos);
    }
    s32 ioctl(u32 cmd, u32, u32, u32 out, u32 outLen) override {
        if (cmd == 0x0B && outLen >= 8) {  // ISFS_GetFileStats: {size, position}
            std::error_code ec;
            ios.mem.write32(virt(out), static_cast<u32>(fs::file_size(mHost, ec)));
            ios.mem.write32(virt(out) + 4, static_cast<u32>(mPos));
        }
        return 0;
    }

private:
    fs::path mHost;
    std::fstream mFile;
    s64 mPos = 0;
    bool mWritten = false;
};

}  // namespace

// ---------------------------------------------------------------- the in-memory NAND
std::string MemoryNand::key(const std::string& guestPath) {
    std::size_t a = 0, b = guestPath.size();
    while (a < b && guestPath[a] == '/') a++;
    while (b > a && guestPath[b - 1] == '/') b--;
    return guestPath.substr(a, b - a);
}

void MemoryNand::addDirs(const std::string& path) {
    for (std::size_t i = path.find('/'); i != std::string::npos; i = path.find('/', i + 1)) dirs.insert(path.substr(0, i));
}

bool MemoryNand::read(const std::string& path, std::vector<u8>& out) {
    std::lock_guard<std::mutex> g(lock);
    const auto it = files.find(key(path));
    if (it == files.end()) return false;
    out = it->second;
    return true;
}

void MemoryNand::write(const std::string& path, std::vector<u8> bytes) {
    std::lock_guard<std::mutex> g(lock);
    const std::string k = key(path);
    addDirs(k);
    files[k] = std::move(bytes);
}

namespace {

bool memExists(MemoryNand& n, const std::string& k) { return k.empty() || n.files.count(k) || n.dirs.count(k); }

class MemFile : public IosDevice {
public:
    MemFile(Ios& ios, std::string path, std::string key) : IosDevice(ios, std::move(path)), mKey(std::move(key)) {}
    ~MemFile() override {
        if (mWritten && ios.fileWritten) ios.fileWritten(fs::path(mKey));
    }
    s32 read(u32 buf, u32 len) override {
        std::lock_guard<std::mutex> g(ios.memNand->lock);
        const std::vector<u8>& f = ios.memNand->files[mKey];
        const u32 n = mPos >= static_cast<s64>(f.size()) ? 0 : static_cast<u32>(std::min<s64>(len, static_cast<s64>(f.size()) - mPos));
        if (n) ios.mem.copy_in(virt(buf), f.data() + mPos, n);
        mPos += n;
        return static_cast<s32>(n);
    }
    s32 write(u32 buf, u32 len) override {
        std::lock_guard<std::mutex> g(ios.memNand->lock);
        std::vector<u8>& f = ios.memNand->files[mKey];
        if (f.size() < static_cast<std::size_t>(mPos) + len) f.resize(static_cast<std::size_t>(mPos) + len);
        ios.mem.copy_out(f.data() + mPos, virt(buf), len);
        mWritten = true;
        mPos += len;
        return static_cast<s32>(len);
    }
    s32 seek(s32 off, u32 whence) override {
        std::lock_guard<std::mutex> g(ios.memNand->lock);
        const s64 size = static_cast<s64>(ios.memNand->files[mKey].size());
        mPos = std::max<s64>(0, (whence == 0 ? 0 : whence == 1 ? mPos : size) + off);
        return static_cast<s32>(mPos);
    }
    s32 ioctl(u32 cmd, u32, u32, u32 out, u32 outLen) override {
        if (cmd == 0x0B && outLen >= 8) {  // ISFS_GetFileStats: {size, position}
            std::lock_guard<std::mutex> g(ios.memNand->lock);
            ios.mem.write32(virt(out), static_cast<u32>(ios.memNand->files[mKey].size()));
            ios.mem.write32(virt(out) + 4, static_cast<u32>(mPos));
        }
        return 0;
    }

private:
    std::string mKey;
    s64 mPos = 0;
    bool mWritten = false;
};

// /dev/fs on the in-memory NAND: the same requests FsDevice handles on a host folder.
s32 memFsIoctl(Ios& ios, u32 cmd, u32 in, u32 out, u32 outLen) {
    WiiMemory& m = ios.mem;
    MemoryNand& n = *ios.memNand;
    switch (cmd) {
    case 0x03:    // CreateDir
    case 0x09: {  // CreateFile
        const std::string k = MemoryNand::key(readCString(m, virt(in) + 6, 64));
        std::lock_guard<std::mutex> g(n.lock);
        if (memExists(n, k)) return FS_EEXIST;
        n.addDirs(k);
        if (cmd == 0x03) n.dirs.insert(k);
        else n.files[k];
        return 0;
    }
    case 0x07: {  // Delete (a file, or a folder and everything in it)
        const std::string k = MemoryNand::key(readCString(m, virt(in), 64));
        std::lock_guard<std::mutex> g(n.lock);
        const std::string below = k + "/";
        for (auto it = n.files.begin(); it != n.files.end();) it = it->first == k || it->first.rfind(below, 0) == 0 ? n.files.erase(it) : std::next(it);
        for (auto it = n.dirs.begin(); it != n.dirs.end();) it = *it == k || it->rfind(below, 0) == 0 ? n.dirs.erase(it) : std::next(it);
        return 0;
    }
    case 0x08: {  // Rename {old[64], new[64]}
        const std::string a = MemoryNand::key(readCString(m, virt(in), 64)), b = MemoryNand::key(readCString(m, virt(in) + 64, 64));
        bool file = false;
        {
            std::lock_guard<std::mutex> g(n.lock);
            if (a.empty() || !memExists(n, a)) return FS_ENOENT;
            n.addDirs(b);
            if (const auto it = n.files.find(a); it != n.files.end()) {
                std::vector<u8> bytes = std::move(it->second);
                n.files.erase(it);
                n.files[b] = std::move(bytes);
                file = true;
            } else {
                const std::string below = a + "/";
                std::map<std::string, std::vector<u8>> moved;
                for (auto it = n.files.begin(); it != n.files.end();) {
                    if (it->first.rfind(below, 0) == 0) moved[b + it->first.substr(a.size())] = std::move(it->second), it = n.files.erase(it);
                    else ++it;
                }
                std::set<std::string> dirs;
                for (auto it = n.dirs.begin(); it != n.dirs.end();) {
                    if (*it == a || it->rfind(below, 0) == 0) dirs.insert(b + it->substr(a.size())), it = n.dirs.erase(it);
                    else ++it;
                }
                for (auto& [k, v] : moved) n.files[k] = std::move(v);
                n.dirs.insert(dirs.begin(), dirs.end());
            }
        }
        // a file written elsewhere first (the SDK's NANDSafe copies in /tmp) has reached its place
        if (file && ios.fileWritten) ios.fileWritten(fs::path(b));
        return 0;
    }
    case 0x06: {  // GetAttr
        const std::string k = MemoryNand::key(readCString(m, virt(in), 64));
        {
            std::lock_guard<std::mutex> g(n.lock);
            if (!memExists(n, k)) return FS_ENOENT;
        }
        for (u32 i = 0; i < outLen; i += 4) m.write32(virt(out) + i, 0);
        return 0;
    }
    default:
        for (u32 i = 0; i < outLen && out; i += 4) m.write32(virt(out) + i, 0);
        return 0;
    }
}

// ReadDir on the in-memory NAND: the names directly inside a folder.
bool memReadDir(Ios& ios, const std::string& path, std::vector<std::string>& names) {
    MemoryNand& n = *ios.memNand;
    const std::string k = MemoryNand::key(path);
    std::lock_guard<std::mutex> g(n.lock);
    if (!k.empty() && !n.dirs.count(k)) return false;
    const std::string below = k.empty() ? std::string() : k + "/";
    std::set<std::string> out;
    auto take = [&](const std::string& p) {
        if (p.size() <= below.size() || p.compare(0, below.size(), below) != 0) return;
        const std::string rest = p.substr(below.size());
        if (rest.find('/') == std::string::npos) out.insert(rest);
    };
    for (const auto& [p, v] : n.files) take(p);
    for (const std::string& d : n.dirs) take(d);
    names.assign(out.begin(), out.end());
    return true;
}

}  // namespace

namespace {

// A guest NAND path that could leave the NAND folder on the host: parent steps, drive letters, backslashes.
bool unsafeNandPath(const std::string& p) {
    return p.find("..") != std::string::npos || p.find(':') != std::string::npos || p.find('\\') != std::string::npos;
}

// ---------------------------------------------------------------- /dev/fs
class FsDevice : public IosDevice {
public:
    using IosDevice::IosDevice;
    s32 ioctl(u32 cmd, u32 in, u32, u32 out, u32 outLen) override {
        if (ios.memNand) return memFsIoctl(ios, cmd, in, out, outLen);
        WiiMemory& m = ios.mem;
        switch (cmd) {
        case 0x03:    // CreateDir  {owner, gid, path[64], attrs...}
        case 0x09: {  // CreateFile
            const std::string p = readCString(m, virt(in) + 6, 64);
            if (unsafeNandPath(p)) return FS_ENOENT;
            const fs::path host = ios.nandRoot / p.substr(p.empty() || p[0] != '/' ? 0 : 1);
            std::error_code ec;
            if (fs::exists(host, ec)) {
                return FS_EEXIST;
            }
            if (cmd == 0x03) {
                fs::create_directories(host, ec);
            } else {
                fs::create_directories(host.parent_path(), ec);
                std::ofstream(host, std::ios::binary).close();
            }
            return 0;
        }
        case 0x07: {  // Delete
            const std::string p = readCString(m, virt(in), 64);
            if (unsafeNandPath(p)) return FS_ENOENT;
            std::error_code ec;
            fs::remove_all(ios.nandRoot / p.substr(p.empty() || p[0] != '/' ? 0 : 1), ec);
            return 0;
        }
        case 0x08: {  // Rename {old[64], new[64]}
            const std::string a = readCString(m, virt(in), 64), b = readCString(m, virt(in) + 64, 64);
            if (unsafeNandPath(a) || unsafeNandPath(b)) return FS_ENOENT;
            std::error_code ec;
            const fs::path pb = ios.nandRoot / b.substr(b.empty() || b[0] != '/' ? 0 : 1);
            fs::create_directories(pb.parent_path(), ec);
            fs::rename(ios.nandRoot / a.substr(a.empty() || a[0] != '/' ? 0 : 1), pb, ec);
            return ec ? FS_ENOENT : 0;
        }
        case 0x06: {  // GetAttr: report the file as existing if the host file does
            const std::string p = readCString(m, virt(in), 64);
            if (unsafeNandPath(p)) return FS_ENOENT;
            std::error_code ec;
            if (!fs::exists(ios.nandRoot / p.substr(p.empty() || p[0] != '/' ? 0 : 1), ec)) {
                return FS_ENOENT;
            }
            for (u32 i = 0; i < outLen; i += 4) {
                m.write32(virt(out) + i, 0);
            }
            return 0;
        }
        default:
            for (u32 i = 0; i < outLen && out; i += 4) {
                m.write32(virt(out) + i, 0);
            }
            return 0;
        }
    }
    s32 ioctlv(u32 cmd, u32 numIn, u32 numOut, u32 vec) override {
        WiiMemory& m = ios.mem;
        if (cmd == 0x04) {  // ReadDir {path} -> {count} or {names, count}
            const std::string p = readCString(m, virt(m.read32(virt(vec))), 64);
            std::vector<std::string> names;
            if (unsafeNandPath(p)) return FS_ENOENT;
            if (ios.memNand) {
                if (!memReadDir(ios, p, names)) return FS_ENOENT;
            } else {
                const fs::path host = ios.nandRoot / p.substr(p.empty() || p[0] != '/' ? 0 : 1);
                std::error_code ec;
                if (!fs::is_directory(host, ec)) {
                    return FS_ENOENT;
                }
                for (auto& e : fs::directory_iterator(host, ec)) {
                    names.push_back(e.path().filename().string());
                }
            }
            if (numOut == 1) {
                m.write32(virt(m.read32(virt(vec) + 8)), static_cast<u32>(names.size()));
            } else if (numOut >= 2) {
                u32 dst = virt(m.read32(virt(vec) + 16));
                for (const auto& n : names) {
                    m.copy_in(dst, n.c_str(), static_cast<u32>(n.size() + 1));
                    dst += static_cast<u32>(n.size() + 1);
                }
                m.write32(virt(m.read32(virt(vec) + 24)), static_cast<u32>(names.size()));
            }
            return 0;
        }
        return IosDevice::ioctlv(cmd, numIn, numOut, vec);
    }
};

// ---------------------------------------------------------------- /dev/es
class EsDevice : public IosDevice {
public:
    using IosDevice::IosDevice;
    s32 ioctlv(u32 cmd, u32 numIn, u32 numOut, u32 vec) override {
        WiiMemory& m = ios.mem;
        const u32 outVec = virt(vec) + numIn * 8;
        auto outPtr = [&](u32 i) { return virt(m.read32(outVec + i * 8)); };
        constexpr u64 kTitle = 0x0001000053423445ull;  // 00010000-SB4E
        switch (cmd) {
        case 0x20:  // GetTitleID
            if (numOut) {
                m.write64(outPtr(0), kTitle);
            }
            return 0;
        case 0x1D: {  // GetDataDir
            const char dir[] = "/title/00010000/53423445/data";
            if (numOut) {
                m.copy_in(outPtr(0), dir, sizeof(dir));
            }
            return 0;
        }
        default:
            return IosDevice::ioctlv(cmd, numIn, numOut, vec);
        }
    }
};

// ---------------------------------------------------------------- /dev/stm/eventhook
class StmEventHook : public IosDevice {
public:
    using IosDevice::IosDevice;
    s32 ioctl(u32 cmd, u32 in, u32 inLen, u32 out, u32 outLen) override {
        if (cmd == 0x1000) {
            return Ios::kNoReply;  // held until a power/reset event (none yet)
        }
        return IosDevice::ioctl(cmd, in, inLen, out, outLen);
    }
};

// ---------------------------------------------------------------- /dev/di (DVD)
class DiDevice : public IosDevice {
public:
    DiDevice(Ios& ios, std::string path) : IosDevice(ios, std::move(path)) { buildMap(); }

    s32 ioctl(u32 cmd, u32 in, u32, u32 out, u32 outLen) override {
        WiiMemory& m = ios.mem;
        const u32 code = m.read32(virt(in)) >> 24;
        switch (code) {
        case 0x70:  // ReadDiscID: first 0x20 bytes of the disc header
            readDisc(0, out, std::min<u32>(outLen, 0x20));
            return 1;
        case 0x71: {  // Read {len, offset>>2}
            const u32 len = m.read32(virt(in) + 4);
            const u64 off = static_cast<u64>(m.read32(virt(in) + 8)) << 2;
            readDisc(off, out, std::min(len, outLen));
            // A real drive streams at a few MB/s; games rely on that pacing (loader threads
            // outrank the main thread and would otherwise exhaust heaps before buffers are freed).
            if (ios.discBytesPerSecond > 0) {
                const double secs = ios.discLatencySeconds + std::min(len, outLen) / ios.discBytesPerSecond;
                ios.replyDelay = static_cast<u64>(secs * 729.0e6);
            }
            return 1;
        }
        case 0x7A:  // GetCoverStatus: cover closed, disc present
            if (out) m.write32(virt(out), 2);
            return 1;
        case 0x88:  // GetStatus
        case 0x7F:  // GetCoverRegister
            if (out) m.write32(virt(out), 0);
            return 1;
        default:
            if (out) {
                for (u32 i = 0; i < outLen; i += 4) m.write32(virt(out) + i, 0);
            }
            return 1;  // DI_SUCCESS
        }
    }
    s32 ioctlv(u32 cmd, u32 numIn, u32 numOut, u32 vec) override {
        if ((cmd & 0xFF) == 0x8B) {  // OpenPartition
            return 1;
        }
        IosDevice::ioctlv(cmd, numIn, numOut, vec);
        return 1;
    }

private:
    struct Span {
        u64 off;
        u64 size;
        fs::path host;
    };

    void add(u64 off, const fs::path& p) {
        std::error_code ec;
        const auto sz = fs::file_size(p, ec);
        if (!ec && sz) {
            mSpans.push_back({off, sz, p});
        }
    }

    void buildMap() {
        const fs::path sys = ios.gameData / "sys";
        std::vector<u8> boot;
        std::ifstream b(sys / "boot.bin", std::ios::binary);
        boot.assign(std::istreambuf_iterator<char>(b), {});
        add(0, sys / "boot.bin");
        add(0x440, sys / "bi2.bin");
        add(0x2440, sys / "apploader.img");
        if (boot.size() >= 0x428) {
            auto be = [&](std::size_t o) { return (u32(boot[o]) << 24) | (u32(boot[o + 1]) << 16) | (u32(boot[o + 2]) << 8) | u32(boot[o + 3]); };
            add(static_cast<u64>(be(0x420)) << 2, sys / "main.dol");
            add(static_cast<u64>(be(0x424)) << 2, sys / "fst.bin");
        }
        std::vector<u8> fst = ios.fst;
        if (fst.empty()) {
            std::ifstream f(sys / "fst.bin", std::ios::binary);
            fst.assign(std::istreambuf_iterator<char>(f), {});
        }
        walkFst(fst, [&](u32, const std::string& rel, u32 offWord, u32) {
            add(static_cast<u64>(offWord) << 2, discHostPath(ios.gameData, ios.patchRoots, rel));
        });
        std::sort(mSpans.begin(), mSpans.end(), [](const Span& x, const Span& y) { return x.off < y.off; });
        if (ios.log) {
            ios.log("[ios] /dev/di: " + std::to_string(mSpans.size()) + " disc file spans mapped");
        }
    }

    void readDisc(u64 off, u32 out, u32 len) {
        WiiMemory& m = ios.mem;
        u32 done = 0;
        while (done < len) {
            const u64 at = off + done;
            auto it = std::upper_bound(mSpans.begin(), mSpans.end(), at, [](u64 v, const Span& s) { return v < s.off; });
            u32 n = len - done;
            bool filled = false;
            if (it != mSpans.begin()) {
                const Span& s = *std::prev(it);
                if (at < s.off + s.size) {
                    n = static_cast<u32>(std::min<u64>(n, s.off + s.size - at));
                    std::ifstream f(s.host, std::ios::binary);
                    f.seekg(static_cast<std::streamoff>(at - s.off));
                    std::vector<char> tmp(n);
                    f.read(tmp.data(), n);
                    m.copy_in(virt(out) + done, tmp.data(), n);
                    filled = true;
                }
            }
            if (!filled) {
                if (it != mSpans.end()) {
                    n = static_cast<u32>(std::min<u64>(n, it->off - at));
                }
                m.fill(virt(out) + done, 0, n);
            }
            done += n;
        }
    }

    std::vector<Span> mSpans;
};

}  // namespace

// ---------------------------------------------------------------- generic device
s32 IosDevice::read(u32, u32 len) { return static_cast<s32>(len); }
s32 IosDevice::write(u32, u32 len) { return static_cast<s32>(len); }
s32 IosDevice::seek(s32, u32) { return 0; }
s32 IosDevice::ioctl(u32, u32, u32, u32 out, u32 outLen) {
    for (u32 i = 0; out && i < outLen; i += 4) {
        ios.mem.write32(virt(out) + i, 0);
    }
    return 0;
}
s32 IosDevice::ioctlv(u32, u32 numIn, u32 numOut, u32 vec) {
    for (u32 i = 0; i < numOut; i++) {
        const u32 p = virt(ios.mem.read32(virt(vec) + (numIn + i) * 8));
        const u32 len = ios.mem.read32(virt(vec) + (numIn + i) * 8 + 4);
        if (p && len && ios.mem.isMapped(p, len)) {
            ios.mem.fill(p, 0, len);
        }
    }
    return 0;
}

// ---------------------------------------------------------------- dispatcher
Ios::Ios(WiiMemory& m, fs::path gd, fs::path nand) : mem(m), gameData(std::move(gd)), nandRoot(std::move(nand)) {}
Ios::~Ios() = default;

s32 Ios::open(const std::string& path, u32 mode) {
    std::unique_ptr<IosDevice> dev;
    if (path == "/dev/fs") {
        dev = std::make_unique<FsDevice>(*this, path);
    } else if (path == "/dev/es") {
        dev = std::make_unique<EsDevice>(*this, path);
    } else if (path == "/dev/stm/eventhook") {
        dev = std::make_unique<StmEventHook>(*this, path);
    } else if (path == "/dev/di") {
        dev = std::make_unique<DiDevice>(*this, path);
    } else if (path.rfind("/dev/", 0) == 0) {
        dev = std::make_unique<IosDevice>(*this, path);
    } else if (unsafeNandPath(path)) {
        if (log) log("[ios] open " + path + " -> ENOENT (unsafe path)");
        return FS_ENOENT;
    } else if (memNand) {
        const std::string k = MemoryNand::key(path);
        bool have = false;
        {
            std::lock_guard<std::mutex> g(memNand->lock);
            have = memNand->files.count(k) != 0;
        }
        if (!have) {
            if (log) log("[ios] open " + path + " -> ENOENT (memory NAND)");
            return FS_ENOENT;
        }
        dev = std::make_unique<MemFile>(*this, path, k);
    } else {
        const fs::path host = nandRoot / path.substr(path.empty() || path[0] != '/' ? 0 : 1);
        std::error_code ec;
        if (!fs::is_regular_file(host, ec)) {
            if (log) log("[ios] open " + path + " -> ENOENT");
            return FS_ENOENT;
        }
        auto f = std::make_unique<NandFile>(*this, path, host, mode);
        if (!f->ok()) {
            return FS_ENOENT;
        }
        dev = std::move(f);
    }
    const s32 fd = mNextFd++;
    if (log) log("[ios] open " + path + " -> fd " + std::to_string(fd));
    mFds[fd] = std::move(dev);
    return fd;
}

s64 Ios::execute(u32 addr) {
    replyDelay = 0;
    const u32 v = virt(addr);
    const u32 cmd = mem.read32(v);
    const s32 fd = static_cast<s32>(mem.read32(v + 8));
    u32 arg[5];
    for (int i = 0; i < 5; i++) {
        arg[i] = mem.read32(v + 12 + i * 4);
    }
    s32 result = IPC_EINVAL;
    auto it = mFds.find(fd);
    IosDevice* dev = it == mFds.end() ? nullptr : it->second.get();
    switch (cmd) {
    case Open: result = open(readCString(mem, virt(arg[0]), 64), arg[1]); break;
    case Close:
        if (dev) {
            mFds.erase(it);
            result = 0;
        }
        break;
    case Read: result = dev ? dev->read(arg[0], arg[1]) : IPC_EINVAL; break;
    case Write: result = dev ? dev->write(arg[0], arg[1]) : IPC_EINVAL; break;
    case Seek: result = dev ? dev->seek(static_cast<s32>(arg[0]), arg[1]) : IPC_EINVAL; break;
    case Ioctl:
        result = dev ? dev->ioctl(arg[0], arg[1], arg[2], arg[3], arg[4]) : IPC_EINVAL;
        if (log && dev && dev->path != "/dev/di") log("[ios] ioctl " + dev->path + " " + hex(arg[0]) + " -> " + std::to_string(result));
        break;
    case Ioctlv:
        result = dev ? dev->ioctlv(arg[0], arg[1], arg[2], arg[3]) : IPC_EINVAL;
        if (log && dev) log("[ios] ioctlv " + dev->path + " " + hex(arg[0]) + " -> " + std::to_string(result));
        break;
    default:
        if (log) log("[ios] unknown command " + std::to_string(cmd));
        break;
    }
    if (result == kNoReply) {
        return -1;
    }
    // Reply in place: result, command -> REPLY, original command kept at +8.
    mem.write32(v + 4, static_cast<u32>(result));
    mem.write32(v + 8, cmd);
    mem.write32(v, Reply);
    return static_cast<s64>(replyDelay);
}

}  // namespace g2c
