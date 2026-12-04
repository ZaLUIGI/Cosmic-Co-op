#pragma once

// G2C_PROF_SAMPLE=<file> (testing, Windows, with G2C_GUI_STATS=1): where the guest thread spends its
// time. A thread of its own stops the guest thread about a thousand times a second and notes where
// it was; the guest thread sorts those places (compiled code by guest function, the rest by module
// and offset, see Machine::sampleReport) and rewrites <file> every 600 VI frames with the counts
// since the start; G2C_PROF_SAMPLE_SKIP=<VI frames> leaves out those first frames (in 600-frame
// steps), loading for instance. tools/prof_report.py names the offsets in the executable with the
// linker's map file.

#include <atomic>
#include <cstdint>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace g2c {

class GuestSampler {
public:
    ~GuestSampler();
    // Starts sampling the calling thread.
    void start();
    // A place the thread was: its instruction pointer and the first return address into the
    // executable among the top 16 stack slots (0: none), the caller of a leaf function like memcpy.
    struct Sample {
        std::uint64_t ip, top;
    };
    // The places noted since the last call.
    std::vector<Sample> take();
    // "N\t+0x<offset>" in the executable (offsets in 16-byte steps), "M\t<module>" in another
    // module, "?\t?" in none.
    static std::string nativeKey(std::uint64_t ip);
    // "C\t+0x<offset>\t+0x<offset>" when the ip and that return address are both in the
    // executable, else empty.
    static std::string callerKey(const Sample& s);

private:
    void run();
    void* mThread = nullptr;  // the sampled thread (HANDLE)
    std::thread mWorker;
    std::atomic<bool> mStop{false};
    std::mutex mLock;
    std::vector<Sample> mSamples;
};

}  // namespace g2c
