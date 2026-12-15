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
        PowerUpBar,                             // the power-up switcher's bar, opened and closed
        Count
    };
    static constexpr int kNoPad = -1;
    // Gamepad codes: SDL_GamepadButton values, then the two triggers.
    static constexpr int kPadLeftTrigger = 100, kPadRightTrigger = 101;

    int key[Count];  // SDL_Scancode, SDL_SCANCODE_UNKNOWN when unbound
    int pad[Count];  // gamepad code, kNoPad when unbound
    // Mouse buttons in play (in the game's own menus left is A and right is B): Left, Right,
    // Middle, Side 1, Side 2. Each holds the action it presses, or -1 for nothing. Bound on the
    // Controls page like a key: an action's row waits for a key, a gamepad button or a mouse button.
    static constexpr int kMouseButtons = 5;
    int mouse[kMouseButtons];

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
    void resetAction(int action);  // one action's key, gamepad button and mouse buttons back to their defaults
    void setMouse(int action, int button) { mouse[button] = action; }  // (the action that had the button loses it)
    int mouseFor(int action) const;  // a mouse button that presses the action, or -1

    // What a mouse button can press: the Wii inputs, and the power-up bar.
    static constexpr int kMouseActions[] = {A, B, Z, C, Spin, Plus, Minus, One, Two, DpadUp, DpadDown, DpadLeft, DpadRight, PowerUpBar};
    static bool isMouseAction(int action);
    void resetMouse(int button);
    static int mouseDefault(int button);       // the action a button presses by default, or -1
    static const char* mouseName(int button);  // "Left click" ...
    static const char* mouseId(int button);    // stored in settings.ini

    static const char* actionName(int action);  // shown in the menu: what it does in the game
    static const char* actionHelp(int action);  // the menu's explanation line
    static const char* actionId(int action);    // stored in settings.ini
    static const char* keyName(int scancode);
    static const char* padName(int code);
};

}  // namespace g2c
