#include "host_perf.hpp"

#ifdef _WIN32
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#endif

namespace g2c {

void hostPerfInit() {
#ifdef _WIN32
    // Windows applies EcoQoS (lower clock speed, efficiency cores) to processes it judges to be in
    // the background. The emulated console needs its two busy threads at full speed regardless.
    PROCESS_POWER_THROTTLING_STATE s{};
    s.Version = PROCESS_POWER_THROTTLING_CURRENT_VERSION;
    s.ControlMask = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
    s.StateMask = 0;
    SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, &s, sizeof(s));
#endif
}

}  // namespace g2c
