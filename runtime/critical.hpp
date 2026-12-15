#pragma once

// Critical errors: the ones a player with a problem needs in log.txt. logCritical writes
// "[critical] <where>: <what>" to the console and to the sink the launcher sets (log.txt and the crash
// report's last lines), from any thread and before the game's own log is running.
// guarded() and guardedThread() catch what a piece of code throws, so an exception names itself in the
// log instead of ending the program without a word:
//   - guarded: an optional job (the updater, Discord, an icon render). Logged, the job ends, the game
//     goes on.
//   - guardedThread: a thread the game can't run without (the game's CPU, the GX worker, the renderer).
//     Logged, then the fatal handler writes a crash report and the program ends.

#include <functional>
#include <string>

namespace g2c {

void setCriticalSink(std::function<void(const std::string& line)> sink);
void logCritical(const std::string& where, const std::string& what);

// What a thread that can't go on calls after logging (the launcher: a crash report and its message
// box). The program ends when it returns.
void setFatalHandler(std::function<void(const std::string& where, const std::string& what)> handler);
[[noreturn]] void fatal(const std::string& where, const std::string& what);

// Inside a catch block: the exception's type and message ("std::out_of_range: stoul argument out of range").
std::string describeCurrentException();

// An exception nothing caught (std::terminate) goes through fatal() from now on.
void installTerminateHandler();

template <class F>
bool guarded(const char* where, F&& job) noexcept {
    try {
        job();
        return true;
    } catch (...) {
        logCritical(where, describeCurrentException());
        return false;
    }
}

template <class F>
void guardedThread(const char* where, F&& body) noexcept {
    try {
        body();
    } catch (...) {
        fatal(where, describeCurrentException());
    }
}

}  // namespace g2c
