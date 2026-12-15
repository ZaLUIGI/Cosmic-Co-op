// UPnP port opening for hosting (Windows NAT COM API, natupnp.h): the router forwards the game's
// UDP port by itself, so friends can reach a host who never touched the router. Asynchronous: the
// public calls only queue a job for one worker thread. G2C_NO_UPNP=1 turns it off (tests).
#include "coop_net.hpp"
#include "critical.hpp"

#include <cstdio>
#include <cstdlib>

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define _WINSOCK_DEPRECATED_NO_WARNINGS
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <natupnp.h>
#include <objbase.h>

#include <chrono>
#include <condition_variable>
#include <deque>
#include <map>
#include <mutex>
#include <string>
#include <thread>

namespace g2c {
namespace {

template <typename... A>
void say(const char* fmt, A... a) {
    std::printf(fmt, a...);
    std::fflush(stdout);
}

struct Job {
    bool open;
    int port;
};

// The worker owns every COM object; jobs come in through post().
struct Router {
    std::mutex m;
    std::condition_variable cv, idle;
    std::deque<Job> jobs;
    std::map<int, int> mapped;  // internal port -> external port (touched by the worker only)
    std::map<int, int> exitMap; // a copy for the destructor, under m
    std::thread worker;
    bool busy = false, quit = false, started = false;

    void post(bool open, int port) {
        static const bool off = std::getenv("G2C_NO_UPNP") != nullptr;
        if (off) return;
        std::lock_guard<std::mutex> g(m);
        if (quit) return;
        jobs.push_back({open, port});
        if (!started) started = true, worker = std::thread([this] { guarded("the router (UPnP) thread", [this] { run(); }); });
        cv.notify_all();
    }

    static IStaticPortMappingCollection* collection(IUPnPNAT* nat) {
        for (int i = 0; i < 3; i++) {
            IStaticPortMappingCollection* coll = nullptr;
            if (SUCCEEDED(nat->get_StaticPortMappingCollection(&coll)) && coll) return coll;
            if (i < 2) Sleep(1000);
        }
        return nullptr;
    }

    // This PC's LAN address: a UDP connect() picks the route's interface; nothing is sent.
    static std::wstring localIp() {
        std::wstring out;
        WSADATA w;
        WSAStartup(MAKEWORD(2, 2), &w);
        SOCKET s = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
        if (s != INVALID_SOCKET) {
            sockaddr_in to{};
            to.sin_family = AF_INET, to.sin_port = htons(53);
            inet_pton(AF_INET, "8.8.8.8", &to.sin_addr);
            sockaddr_in me{};
            int len = sizeof me;
            if (connect(s, reinterpret_cast<sockaddr*>(&to), sizeof to) == 0 && getsockname(s, reinterpret_cast<sockaddr*>(&me), &len) == 0) {
                char ip[32] = {};
                inet_ntop(AF_INET, &me.sin_addr, ip, sizeof ip);
                out.assign(ip, ip + std::char_traits<char>::length(ip));
            }
            closesocket(s);
        }
        WSACleanup();
        return out;
    }

    void doOpen(int port) {
        IUPnPNAT* nat = nullptr;
        HRESULT hr = CoCreateInstance(CLSID_UPnPNAT, nullptr, CLSCTX_ALL, IID_IUPnPNAT, reinterpret_cast<void**>(&nat));
        if (FAILED(hr) || !nat) {
            say("[coop] router: no UPnP (Windows NAT service unavailable, 0x%08lx)\n", static_cast<unsigned long>(hr));
            return;
        }
        IStaticPortMappingCollection* coll = collection(nat);
        if (!coll) {
            say("[coop] router: no UPnP (the router didn't answer; UPnP may be off in the router)\n");
            nat->Release();
            return;
        }
        const std::wstring ip = localIp();
        BSTR proto = SysAllocString(L"UDP"), local = SysAllocString(ip.c_str()), desc = SysAllocString(L"Galaxy2Coop");
        hr = E_FAIL;
        for (int ext = port; ext < port + 4; ext++) {
            IStaticPortMapping* map = nullptr;
            hr = coll->Add(ext, proto, port, local, VARIANT_TRUE, desc, &map);
            if (hr != S_OK || !map) continue;
            BSTR ex = nullptr;
            map->get_ExternalIPAddress(&ex);
            say("[coop] router: opened UDP %d (%ls:%d)\n", port, ex ? ex : L"?", ext);
            if (ex) SysFreeString(ex);
            map->Release();
            std::lock_guard<std::mutex> g(m);
            mapped[port] = ext, exitMap[port] = ext;
            break;
        }
        if (hr != S_OK) say("[coop] router: no UPnP (the router refused port %d, 0x%08lx)\n", port, static_cast<unsigned long>(hr));
        SysFreeString(proto), SysFreeString(local), SysFreeString(desc);
        coll->Release();
        nat->Release();
    }

    void doClose(int port) {
        auto it = mapped.find(port);
        if (it == mapped.end()) return;
        const int ext = it->second;
        mapped.erase(it);
        {
            std::lock_guard<std::mutex> g(m);
            exitMap.erase(port);
        }
        IUPnPNAT* nat = nullptr;
        if (FAILED(CoCreateInstance(CLSID_UPnPNAT, nullptr, CLSCTX_ALL, IID_IUPnPNAT, reinterpret_cast<void**>(&nat))) || !nat) return;
        IStaticPortMappingCollection* coll = nullptr;
        if (SUCCEEDED(nat->get_StaticPortMappingCollection(&coll)) && coll) {
            BSTR proto = SysAllocString(L"UDP");
            if (SUCCEEDED(coll->Remove(ext, proto))) say("[coop] router: closed UDP %d\n", port);
            SysFreeString(proto);
            coll->Release();
        }
        nat->Release();
    }

    void run() {
        CoInitializeEx(nullptr, COINIT_MULTITHREADED);
        for (;;) {
            Job j;
            {
                std::unique_lock<std::mutex> g(m);
                busy = false;
                idle.notify_all();
                cv.wait(g, [this] { return !jobs.empty(); });
                j = jobs.front();
                jobs.pop_front();
                busy = true;
            }
            if (j.open) doOpen(j.port);
            else doClose(j.port);
        }
    }

    // At exit: take down what is still open (3 s at most), then leave the thread behind.
    ~Router() {
        std::unique_lock<std::mutex> g(m);
        if (!started) return;
        for (const auto& kv : exitMap) jobs.push_back({false, kv.first});
        quit = true;
        cv.notify_all();
        idle.wait_for(g, std::chrono::seconds(3), [this] { return jobs.empty() && !busy; });
        if (worker.joinable()) worker.detach();
    }
};

Router& router() {
    static Router r;
    return r;
}

}  // namespace

void routerOpen(int udpPort) { router().post(true, udpPort); }
void routerClose(int udpPort) { router().post(false, udpPort); }

}  // namespace g2c
#else
namespace g2c {
void routerOpen(int) {}
void routerClose(int) {}
}  // namespace g2c
#endif
