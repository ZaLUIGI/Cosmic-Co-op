#include "input_binds.hpp"

namespace g2c {

namespace {

struct Default {
    const char* id;    // settings.ini key (unchanged from earlier versions)
    const char* name;  // what it does, with the Wii input in brackets
    const char* help;
    int key;
    int pad;
};

const Default kDefaults[InputBinds::Count] = {
    {"stick_up", "Move forward", "Walks Mario forward (Nunchuk stick up). The gamepad's left stick also moves him.", SDL_SCANCODE_W, InputBinds::kNoPad},
    {"stick_down", "Move back", "Walks Mario back, toward the camera (Nunchuk stick down).", SDL_SCANCODE_S, InputBinds::kNoPad},
    {"stick_left", "Move left", "Walks Mario left (Nunchuk stick left).", SDL_SCANCODE_A, InputBinds::kNoPad},
    {"stick_right", "Move right", "Walks Mario right (Nunchuk stick right).", SDL_SCANCODE_D, InputBinds::kNoPad},
    {"a", "Jump (A)", "Jump, swim up, confirm in menus, and turn pages of text (Wii Remote A). Left click is A in menus, right click in play.", SDL_SCANCODE_SPACE, SDL_GAMEPAD_BUTTON_SOUTH},
    {"b", "Shoot Star Bits (B)", "Shoots Star Bits at the pointer, Yoshi's tongue, and goes back in menus (Wii Remote B). Right click is B in menus, left click in play.", SDL_SCANCODE_LSHIFT,
     SDL_GAMEPAD_BUTTON_EAST},
    {"z", "Crouch (Z)", "Crouch; in the air, a ground pound; with Jump, long and backward jumps (Nunchuk Z).", SDL_SCANCODE_Q, InputBinds::kPadLeftTrigger},
    {"c", "Center camera (C)", "Puts the camera back behind Mario (Nunchuk C).", SDL_SCANCODE_F, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER},
    {"spin", "Spin (shake)", "Spin attack, and the extra lift of a spin jump (shaking the Wii Remote).", SDL_SCANCODE_E, SDL_GAMEPAD_BUTTON_WEST},
    {"plus", "Pause (+)", "Opens the pause menu (Wii Remote +); Esc does too. Holding it in a cutscene can fast-forward it (Gameplay options).", SDL_SCANCODE_RETURN,
     SDL_GAMEPAD_BUTTON_START},
    {"minus", "Minus (-)", "Wii Remote -. In a stage's pause menu it can restart the stage (Gameplay options).", SDL_SCANCODE_BACKSPACE,
     SDL_GAMEPAD_BUTTON_BACK},
    {"home", "Home (HOME)", "Wii Remote HOME.", SDL_SCANCODE_H, SDL_GAMEPAD_BUTTON_GUIDE},
    {"one", "Button 1", "Wii Remote 1. In the pause menu it can switch Mario and Luigi (Gameplay options).", SDL_SCANCODE_1, InputBinds::kNoPad},
    {"two", "Button 2", "Wii Remote 2. Playing as Yoshi, it switches B between his tongue and Star Bits.", SDL_SCANCODE_2, InputBinds::kNoPad},
    {"dpad_up", "Camera up (D-Pad)", "Tilts the free camera up. With the free camera off: first-person view where the game allows it (Wii Remote D-Pad up).", SDL_SCANCODE_UP, SDL_GAMEPAD_BUTTON_DPAD_UP},
    {"dpad_down", "Camera down (D-Pad)", "Tilts the free camera down (Wii Remote D-Pad down).", SDL_SCANCODE_DOWN, SDL_GAMEPAD_BUTTON_DPAD_DOWN},
    {"dpad_left", "Turn camera left (D-Pad)", "Turns the camera left where the game allows it (Wii Remote D-Pad left).", SDL_SCANCODE_LEFT,
     SDL_GAMEPAD_BUTTON_DPAD_LEFT},
    {"dpad_right", "Turn camera right (D-Pad)", "Turns the camera right where the game allows it (Wii Remote D-Pad right).", SDL_SCANCODE_RIGHT,
     SDL_GAMEPAD_BUTTON_DPAD_RIGHT},
    {"center_pointer", "Center pointer", "Puts the pointer back in the middle of the picture: the gamepad's, or the mouse arrow when the mouse is the pointer.",
     SDL_SCANCODE_R, SDL_GAMEPAD_BUTTON_RIGHT_STICK},
    {"fast_forward", "Fast-forward (hold)", "While held, the game runs as fast as your PC allows.", SDL_SCANCODE_GRAVE, InputBinds::kNoPad},
    {"fullscreen", "Switch display mode", "Cycles window, borderless and full screen.", SDL_SCANCODE_F11, InputBinds::kNoPad},
    {"debug_overlay", "Developer panel", "Shows or hides the developer panel (performance and debugging).", SDL_SCANCODE_F1, InputBinds::kNoPad},
    {"player_list", "Co-op player list (hold)", "Online co-op: while held, everyone in the session, where they are, and a warp to them.", SDL_SCANCODE_TAB,
     InputBinds::kNoPad},
    {"chat", "Co-op chat", "Online co-op: opens the chat box (Enter sends, Esc closes). The keyboard goes to the box, not the game. In a session this key wins over Pause (+) if both are Enter; Esc still pauses.",
     SDL_SCANCODE_RETURN, InputBinds::kNoPad},
    {"powerup_bar", "Power-up bar", "With the power-up switcher on (Gameplay options): opens the bar of power-ups along the bottom, and closes it. Pick one with the pointer and Jump (A).",
     SDL_SCANCODE_G, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER},
};

}  // namespace

void InputBinds::reset() {
    for (int i = 0; i < Count; i++) {
        key[i] = kDefaults[i].key;
        pad[i] = kDefaults[i].pad;
    }
    for (int m = 0; m < kMouseButtons; m++) resetMouse(m);
}

void InputBinds::resetAction(int action) {
    key[action] = kDefaults[action].key;
    pad[action] = kDefaults[action].pad;
    for (int m = 0; m < kMouseButtons; m++)
        if (mouse[m] == action || mouseDefault(m) == action) resetMouse(m);
}

int InputBinds::mouseFor(int action) const {
    for (int m = 0; m < kMouseButtons; m++)
        if (mouse[m] == action) return m;
    return -1;
}

bool InputBinds::isMouseAction(int action) {
    for (int a : kMouseActions)
        if (a == action) return true;
    return false;
}

int InputBinds::mouseDefault(int button) { return button == 0 ? B : button == 1 ? A : -1; }

void InputBinds::resetMouse(int button) { mouse[button] = mouseDefault(button); }

const char* InputBinds::mouseName(int button) {
    static const char* const n[kMouseButtons] = {"Left click", "Right click", "Middle click", "Mouse 4", "Mouse 5"};
    return n[button];
}

const char* InputBinds::mouseId(int button) {
    static const char* const n[kMouseButtons] = {"left", "right", "middle", "x1", "x2"};
    return n[button];
}

void InputBinds::moveFastForwardOffTab() {
    if (key[FastForward] == SDL_SCANCODE_TAB) key[FastForward] = SDL_SCANCODE_GRAVE;
    if (key[PlayerList] == SDL_SCANCODE_GRAVE || key[PlayerList] == SDL_SCANCODE_UNKNOWN) key[PlayerList] = SDL_SCANCODE_TAB;
}

void InputBinds::dropClashes(int action) {
    for (int i = 0; i < Count; i++) {
        if (i == action) continue;
        if (key[i] == key[action]) key[action] = SDL_SCANCODE_UNKNOWN;
        if (pad[i] == pad[action]) pad[action] = kNoPad;
    }
}

void InputBinds::setKey(int action, int scancode) {
    for (int i = 0; i < Count; i++) {
        if (i != action && key[i] == scancode) key[i] = key[action];
    }
    key[action] = scancode;
}

void InputBinds::setPad(int action, int code) {
    for (int i = 0; i < Count; i++) {
        if (i != action && pad[i] == code) pad[i] = pad[action];
    }
    pad[action] = code;
}

const char* InputBinds::actionName(int action) { return kDefaults[action].name; }
const char* InputBinds::actionHelp(int action) { return kDefaults[action].help; }
const char* InputBinds::actionId(int action) { return kDefaults[action].id; }

const char* InputBinds::keyName(int scancode) {
    if (scancode == SDL_SCANCODE_UNKNOWN) return "None";
    const char* n = SDL_GetScancodeName(static_cast<SDL_Scancode>(scancode));
    return n && n[0] ? n : "?";
}

const char* InputBinds::padName(int code) {
    if (code == kNoPad) return "None";
    if (code == kPadLeftTrigger) return "LT";
    if (code == kPadRightTrigger) return "RT";
    switch (code) {
    case SDL_GAMEPAD_BUTTON_SOUTH: return "A/Cross";
    case SDL_GAMEPAD_BUTTON_EAST: return "B/Circle";
    case SDL_GAMEPAD_BUTTON_WEST: return "X/Square";
    case SDL_GAMEPAD_BUTTON_NORTH: return "Y/Triangle";
    case SDL_GAMEPAD_BUTTON_LEFT_SHOULDER: return "LB";
    case SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER: return "RB";
    case SDL_GAMEPAD_BUTTON_LEFT_STICK: return "L3";
    case SDL_GAMEPAD_BUTTON_RIGHT_STICK: return "R3";
    case SDL_GAMEPAD_BUTTON_START: return "Start";
    case SDL_GAMEPAD_BUTTON_BACK: return "Back";
    case SDL_GAMEPAD_BUTTON_GUIDE: return "Guide";
    case SDL_GAMEPAD_BUTTON_DPAD_UP: return "D-Up";
    case SDL_GAMEPAD_BUTTON_DPAD_DOWN: return "D-Down";
    case SDL_GAMEPAD_BUTTON_DPAD_LEFT: return "D-Left";
    case SDL_GAMEPAD_BUTTON_DPAD_RIGHT: return "D-Right";
    default: return "Button";
    }
}

}  // namespace g2c
