#pragma once

// First-boot import of the user's own SMG2 (SB4E01) game files.
// Input is a folder produced by Dolphin's "Extract Entire Disc" (sys/main.dol + files/), or an
// RVZ disc image, or an ISO / WBFS (read by the player's own Dolphin).

#include <atomic>
#include <filesystem>
#include <mutex>
#include <string>
#include <thread>

namespace g2c {

constexpr const char* kExpectedDolSha1 = "7d79810889824edd01c4ff02624713060a69818c";

class GameDataImporter {
public:
    enum class State { Idle, Verifying, Converting, Copying, Done, Failed };

    explicit GameDataImporter(std::filesystem::path gameDataDir);
    ~GameDataImporter();

    // True if gameDataDir/sys/main.dol exists and matches the SB4E01 hash.
    bool hasValidGameData() const;

    // Starts verification + copy on a worker thread.
    void start(const std::filesystem::path& extractedRoot);

    State state() const { return mState.load(); }
    bool busy() const { const State s = mState.load(); return s == State::Verifying || s == State::Converting || s == State::Copying; }
    float progress() const;
    std::string message() const;
    const std::filesystem::path& gameDataDir() const { return mGameDataDir; }

private:
    void run(std::filesystem::path root);     // the worker: a disc image goes through Dolphin first, then import()
    void import(std::filesystem::path root);  // verify and copy a folder or an RVZ
    // An .iso/.wbfs is encrypted, so the player's own Dolphin reads it (DolphinTool extract):
    // false when the import stops here (failed), else `root` is what import() takes.
    bool viaDolphin(std::filesystem::path& root, std::filesystem::path& tmp);
    void fail(const std::string& msg);

    std::filesystem::path mGameDataDir;
    std::atomic<State> mState{State::Idle};
    std::atomic<unsigned long long> mDone{0};
    std::atomic<unsigned long long> mTotal{0};
    mutable std::mutex mMsgLock;
    std::string mMessage;
    std::thread mWorker;
    std::filesystem::path mDolphinTool;  // a Dolphin the player dropped on us
    std::filesystem::path mPendingDisc;  // the disc waiting for a Dolphin to be found
    std::atomic<bool> mQuit{false};
};

// Returns the SHA-1 (lower-case hex) of a file, or an empty string on read failure.
std::string sha1_of_file(const std::filesystem::path& path);

}  // namespace g2c
