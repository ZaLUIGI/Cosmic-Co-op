#pragma once

// A real Wii Remote (and its Nunchuk) as the game's controller, the way Dolphin's "Real Wii Remote"
// works: the remote is opened as a HID device (paired over Bluetooth, or through a DolphinBar in mode
// 4, which shows remotes under the same IDs), put in a reporting mode that carries its buttons,
// accelerometer, IR camera and extension, and read on a thread of its own.
//
//   - Buttons and the Nunchuk's stick, C and Z go to the game one to one.
//   - The accelerometers (remote and Nunchuk) reach the game as they are, so the game itself finds
//     the shake that spins, and the Star Ball and the Fluzzard steer by tilt.
//   - The pointer comes from the IR camera's two sensor-bar dots. Without a sensor bar, a remote with
//     MotionPlus aims by its gyroscope (button 1 puts the pointer back in the middle).
//   - Rumble, the player light (LED 1) and the battery level.
//
// One remote, the first found: every player runs their own copy of the game, so the game's channel 0
// is the only one played. The protocol follows wiibrew.org's Wii Remote pages.
//
// The parsing and the pointer are also checked against made-up reports (WiiRemote::selfTest, and
// G2C_WIIMOTE_SIM's stand-in remote). G2C_WIIMOTE_RAW=1 logs the raw reports, for a player's log.txt.
//
// Windows 11's pairing screens can't pair a remote: they want a PIN, which for a remote is this
// computer's Bluetooth address as raw bytes (BluetoothAuthenticateDevice can send it).

#include <atomic>
#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

namespace g2c {

struct WiiRemoteState {
    bool connected = false;
    bool nunchuk = false;
    bool motionPlus = false;     // found (in use only when the pointer is the gyroscope's)
    std::uint32_t buttons = 0;   // WPAD bits (PadInput::buttons), Z and C among them
    float stickX = 0, stickY = 0;          // the Nunchuk's stick, -1..1
    float acc[3] = {0, -1, 0};             // the remote's acceleration in g, KPAD's axes
    float nunchukAcc[3] = {0, -1, 0};
    bool pointerValid = false;
    float pointerX = 0, pointerY = 0;      // -1..1, +y down
    float horizonX = 1, horizonY = 0;      // the sensor bar's direction as the camera sees it
    float dist = 1;                        // metres to the sensor bar, from the dots' spacing
    int dots = 0;                          // sensor-bar dots seen now
    bool gyroPointer = false;              // the pointer is the gyroscope's
    int battery = -1;                      // percent, -1 unknown
    std::string name;                      // "Wii Remote", "Wii Remote Plus"
};

struct WiiRemoteSettings {
    enum Pointer { Auto = 0, SensorBar, Gyro, Off };
    bool enabled = true;
    int pointer = Auto;
    float sensitivity = 1.0f;   // pointer travel
    bool barAbove = true;       // the sensor bar sits above the screen (else below)
    bool invertX = false, invertY = false;
    bool rumble = true;
    bool operator==(const WiiRemoteSettings&) const = default;
};

// What a remote is talked to through: HID, or a stand-in for tests.
struct WiiTransport {
    virtual ~WiiTransport() = default;
    virtual int read(std::uint8_t* buf, int room, int timeoutMs) = 0;  // a report with its ID first; 0 none, -1 gone
    virtual bool write(const std::uint8_t* data, int size) = 0;        // a report with its ID first
};

class WiiRemote {
public:
    using Log = std::function<void(const std::string&)>;
    WiiRemote();
    ~WiiRemote();
    // Starts looking for a remote (every few seconds, on its own thread). `log` gets "[wiimote] ..." lines.
    void start(const WiiRemoteSettings& settings, Log log);
    void stop();
    void setSettings(const WiiRemoteSettings& settings);
    void setRumble(bool on);
    WiiRemoteState state() const;

    // The report parsing and the pointer, run on made-up reports: one line per check in `report`.
    static bool selfTest(std::string& report);
    // For the Controls page: "connected, battery 80%", "looking for one", ...
    static std::string statusText();

private:
    struct Session;
    void run();
    std::vector<std::unique_ptr<WiiTransport>> open();

    mutable std::mutex mLock;
    WiiRemoteState mState;
    WiiRemoteSettings mSettings;
    Log mLog;
    std::thread mThread;
    std::atomic<bool> mQuit{false}, mRumble{false}, mSettingsChanged{false};
    bool mStarted = false;
};

}  // namespace g2c
