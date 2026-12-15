#include "critical.hpp"

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <exception>
#include <mutex>
#include <system_error>
#include <typeinfo>

namespace g2c {
namespace {

std::mutex gLock;
std::function<void(const std::string&)> gSink;
std::function<void(const std::string&, const std::string&)> gFatal;
std::atomic<bool> gDying{false};

}  // namespace

void setCriticalSink(std::function<void(const std::string& line)> sink) {
    std::lock_guard<std::mutex> g(gLock);
    gSink = std::move(sink);
}

void setFatalHandler(std::function<void(const std::string& where, const std::string& what)> handler) {
    std::lock_guard<std::mutex> g(gLock);
    gFatal = std::move(handler);
}

void logCritical(const std::string& where, const std::string& what) {
    const std::string line = "[critical] " + where + ": " + what;
    std::fprintf(stderr, "%s\n", line.c_str());
    std::fflush(stderr);
    std::function<void(const std::string&)> sink;
    {
        // (a thread that died holding the lock must not stop the others from reporting)
        std::unique_lock<std::mutex> g(gLock, std::try_to_lock);
        if (g.owns_lock()) sink = gSink;
    }
    if (!sink) return;
    try {
        sink(line);
    } catch (...) {
    }
}

void fatal(const std::string& where, const std::string& what) {
    logCritical(where, what + " (the game can't go on)");
    if (!gDying.exchange(true)) {
        std::function<void(const std::string&, const std::string&)> handler;
        {
            std::unique_lock<std::mutex> g(gLock, std::try_to_lock);
            if (g.owns_lock()) handler = gFatal;
        }
        if (handler) {
            try {
                handler(where, what);
            } catch (...) {
            }
        }
    }
    std::_Exit(3);
}

std::string describeCurrentException() {
    try {
        throw;
    } catch (const std::system_error& e) {
        return std::string(typeid(e).name()) + ": " + e.what() + " (code " + std::to_string(e.code().value()) + ")";
    } catch (const std::exception& e) {
        return std::string(typeid(e).name()) + ": " + e.what();
    } catch (const std::string& s) {
        return "a string was thrown: " + s;
    } catch (const char* s) {
        return std::string("a string was thrown: ") + (s ? s : "(null)");
    } catch (...) {
        return "an exception of an unknown type";
    }
}

void installTerminateHandler() {
    std::set_terminate([] {
        std::string what = "std::terminate was called with no exception";
        if (std::current_exception()) {
            try {
                std::rethrow_exception(std::current_exception());
            } catch (...) {
                what = describeCurrentException();
            }
        }
        fatal("an exception nothing caught", what);
    });
}

}  // namespace g2c
