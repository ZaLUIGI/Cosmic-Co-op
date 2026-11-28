#pragma once

// IOS (the Wii's ARM-side OS) emulated at the IPC message level.
// The PPC posts 32-byte requests through the Hollywood IPC registers; we execute them on
// native devices (/dev/es, /dev/fs + NAND files, /dev/di, /dev/stm, ...) and post replies.

#include "memory.hpp"

#include <filesystem>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <set>
#include <string>
#include <vector>

namespace g2c {

class IosDevice;

// A NAND kept in memory instead of a host folder (Ios::memNand): files and folders by their path
// below the NAND root, "/"-separated with no leading "/" ("title/00010000/53423445/data/GameData.bin").
// The guest thread reads and writes it through /dev/fs and NAND files; the frontend reads it (under
// `lock`) after a fileWritten notice, and fills it before the game boots. Nothing reaches the disk.
struct MemoryNand {
    std::mutex lock;
    std::map<std::string, std::vector<u8>> files;
    std::set<std::string> dirs;
    static std::string key(const std::string& guestPath);  // "/a/b/" -> "a/b"
    bool read(const std::string& path, std::vector<u8>& out);
    void write(const std::string& path, std::vector<u8> bytes);  // its folders too
    void addDirs(const std::string& path);  // the folders above `path` (lock held)
};

struct IosRequest {
    u32 addr;  // physical address of the request block
    u32 cmd;
    s32 fd;
    u32 args[5];
};

class Ios {
public:
    enum Cmd : u32 { Open = 1, Close = 2, Read = 3, Write = 4, Seek = 5, Ioctl = 6, Ioctlv = 7, Reply = 8 };

    Ios(WiiMemory& mem, std::filesystem::path gameData, std::filesystem::path nandRoot);
    ~Ios();

    // Devices return this to hold a request with no reply (e.g. /dev/stm/eventhook waits for
    // a power/reset button event).
    static constexpr s32 kNoReply = static_cast<s32>(0x80000000);

    // Executes the request at physical address `addr`. Returns the delay in CPU cycles before
    // the reply should be delivered, or -1 if the request is held without a reply.
    s64 execute(u32 addr);

    // Set by a device while executing a request: how long the hardware would take.
    u64 replyDelay = 0;
    // Disc transfer model for /dev/di reads (bytes/s; 0 = instant) and per-command latency.
    double discBytesPerSecond = 8.0e6;
    double discLatencySeconds = 0.0005;

    std::function<void(const std::string&)> log;
    // Called when the game closes a NAND file it wrote to (after the host file is closed).
    std::function<void(const std::filesystem::path&)> fileWritten;
    WiiMemory& mem;
    std::filesystem::path gameData;
    std::filesystem::path nandRoot;
    // When set, the NAND is this, in memory, and nandRoot is not used (fileWritten then gets the
    // file's NAND path, relative).
    std::shared_ptr<MemoryNand> memNand;
    // Disc FST as the game sees it (with patch-root overrides applied) and the patch roots.
    std::vector<u8> fst;
    std::vector<std::filesystem::path> patchRoots;

private:
    s32 open(const std::string& path, u32 mode);

    std::map<s32, std::unique_ptr<IosDevice>> mFds;
    s32 mNextFd = 0;
};

// One open handle; default behaviour succeeds with zeroed outputs.
class IosDevice {
public:
    explicit IosDevice(Ios& ios, std::string path) : ios(ios), path(std::move(path)) {}
    virtual ~IosDevice() = default;
    virtual s32 read(u32 buf, u32 len);
    virtual s32 write(u32 buf, u32 len);
    virtual s32 seek(s32 offset, u32 whence);
    virtual s32 ioctl(u32 cmd, u32 in, u32 inLen, u32 out, u32 outLen);
    // vec points at (ptr,len) pairs: numIn inputs followed by numOut outputs.
    virtual s32 ioctlv(u32 cmd, u32 numIn, u32 numOut, u32 vec);

    Ios& ios;
    std::string path;
};

}  // namespace g2c
