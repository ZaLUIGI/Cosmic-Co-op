#pragma once

// Remappable controls: which keyboard key and which gamepad button drive each Wii Remote /
// Nunchuk input, and the port's own hotkeys (fast-forward, fullscreen, debug overlay). Stored with
// the launcher settings. The gamepad's left and right sticks stay fixed as the Nunchuk stick and
// the pointer.

#include <SDL3/SDL.h>

namespace g2c {

class InputBinds {
public:
    enum Action {
        StickUp, StickDown, StickLeft, StickRight,
        A, B, Z, C, Spin, Plus, Minus, Home, One, Two,
        DpadUp, DpadDown, DpadLeft, DpadRight,
        CenterPointer,                          // the pointer back to the picture's middle (not a Wii input)
        FastForward, Fullscreen, DebugOverlay,  // the port's hotkeys (not Wii inputs)
        PlayerList,                             // online co-op: the player list (held)
        Chat,                                   // online co-op: the text chat box
        Count
    };
    static constexpr int kNoPad = -1;
    // Gamepad codes: SDL_GamepadButton values, then the two triggers.
    static constexpr int kPadLeftTrigger = 100, kPadRightTrigger = 101;

    int key[Count];  // SDL_Scancode, SDL_SCANCODE_UNKNOWN when unbound
    int pad[Count];  // gamepad code, kNoPad when unbound

    InputBinds() { reset(); }
    void reset();

    // Binds, and hands this action's old binding to whatever action held the new one, so nothing
    // silently loses its control.
    // Settings from before the co-op player list: fast-forward leaves Tab (to `) for the list.
    void moveFastForwardOffTab();
    // Settings from before `action` was there: its defaults only where no other action has them.
    void dropClashes(int action);
    void setKey(int action, int scancode);
    void setPad(int action, int code);

    static const char* actionName(int action);  // shown in the menu: what it does in the game
    static const char* actionHelp(int action);  // the menu's explanation line
    static const char* actionId(int action);    // stored in settings.ini
    static const char* keyName(int scancode);
    static const char* padName(int code);
};

}  // namespace g2c
