#pragma once

// Main menu shown over the game's own title screen (Play Solo / Host Co-op / Join Co-op /
// Settings / Exit), its settings page and the "coming soon" dialog.
//
// It is drawn with the game's own layouts from the user's disc: each button is the pause menu's
// button (LayoutData/PauseMenu.arc) with its appear / select / wait / decide animations, and the
// settings and "coming soon" pages use the system dialog (LayoutData/SysInfoWindow.arc) and the
// game's fonts. If those can't be loaded, an ImGui rendition of the same menu is used instead.

#include "launcher_settings.hpp"
#include "layout/nw4r_layout.hpp"
#include "mods.hpp"

#include <SDL3/SDL.h>

#include <filesystem>
#include <functional>
#include <memory>
#include <string>
#include <vector>

struct ImDrawList;

namespace g2c {

// OnlineCoop: the main menu's Host Co-op or Join Co-op was picked (coop_panel.hpp); coopTab() says which (0 host, 1 join).
enum class MenuAction { None, PlaySolo, Exit, SettingsChanged, WindowModeChanged, Warp, CharacterPicked, OnlineCoop };

struct MenuInput {
    bool up = false, down = false, left = false, right = false, confirm = false, back = false;
    bool mouseValid = false;
    float mouseX = 0, mouseY = 0;  // render pixels (layout path) or ImGui points (fallback)
    bool mouseClicked = false;
    bool mouseMoved = false;
    float wheel = 0;   // mouse wheel this frame, positive up
    int rawKey = 0;    // SDL_Scancode pressed this frame (for rebinding), 0 if none
    int rawPad = -1;   // gamepad code pressed this frame (see InputBinds), -1 if none
    int rawMouse = -1; // mouse button pressed this frame (InputBinds::mouse's index: 0 left ... 4), -1 if none
};

class TitleMenu {
public:
    std::function<int(int)> hostQol;  // joined: the host's choice for an option, else -1; those show "(host)" and can't be changed
    std::function<bool()> inSession;  // hosting or joined: the solo-only power-up switcher has no Gameplay row
    static constexpr int kItems = 5;  // Play Solo, Host Co-op, Join Co-op, Settings, Exit

    // Loads the game layouts the menu uses. False: the ImGui fallback is used.
    bool initLayouts(const std::filesystem::path& gameData, Canvas2D* canvas);
    bool usingLayouts() const { return mLr != nullptr; }

    void open(const LauncherSettings& settings);

    // Layout path: input and animation for one frame. `view` is the game picture in render pixels.
    MenuAction update(const MenuInput& in, LauncherSettings& settings, const SDL_FRect& view, float dt);
    // Layout path: draws the menu (after the game picture, before ImGui).
    void render();

    // Layout path: the Back button over the game's file list, while the menu itself is closed.
    // Called every frame; true once the button's decide animation has played after a click.
    bool updateBackButton(bool show, const MenuInput& in, const SDL_FRect& view, float dt);
    void renderBackButton();

    // Layout path, in play: buttons over the game's pause menu, "Character" above "Settings".
    // Returns 1 (Settings) or 2 (Character) once one is clicked and its decide animation has
    // played, else 0. `in` carries the game's pointer (the mouse, or the gamepad's aim) and its
    // click. Settings opens the Settings pages over the paused game; the overlay ends when its pages
    // go back past Settings (overlayOpen() turns false). The game's hand pointer is drawn again
    // over the buttons while it is near them (they cover the one in the game's picture). `withCharacter`
    // false leaves the Character button out (a Hide and Seek round: picking a character does nothing there).
    int updatePauseButtons(bool show, bool withCharacter, const MenuInput& in, const SDL_FRect& view, float dt);
    SDL_FPoint pauseButtonAt(int which) const;  // the middle of Settings (1) or Character (2), render pixels
    void renderPauseButtons();
    void openOverlay(const LauncherSettings& settings);
    // The character list over the paused game (the pause screen's Character button). Picking one
    // returns MenuAction::CharacterPicked (pickedCharacter()) and closes the list.
    void openCharacters(const LauncherSettings& settings);
    int pickedCharacter() const { return mPickedCharacter; }
    void setModsFolder(const std::filesystem::path& mods) { mMods = mods; }
    bool overlayOpen() const { return mOverlay; }

    // Fallback: input and drawing with ImGui inside the game view [x0,y0]-[x1,y1] (ImGui points).
    MenuAction frameImGui(const MenuInput& in, LauncherSettings& settings, float x0, float y0, float x1, float y1);

    // After MenuAction::Warp: the galaxy and mission picked on the Debug Warp page.
    const std::string& warpStage() const { return mWarpStage; }
    int warpMission() const { return mWarpMission; }
    // True while the Controls page waits for a new key or button (hotkeys stay quiet meanwhile).
    bool capturing() const { return mCapturing; }
    int coopTab() const { return mCoopTab; }
    bool onMainPage() const { return mPage == Page::Main; }
    // Over the title, in the game's rectangle (x0..x1, y0..y1): the version in the corner ("v0.9.7
    // Beta", on every page) and, on the main page, the team's credit at the foot.
    static void drawCredits(ImDrawList* dl, float x0, float y0, float x1, float y1, bool mainPage);

private:
    enum class Page { Main, Settings, ComingSoon, Controls, Warp, Gameplay, Characters, Mods };
    enum class Anim { Idle, Appear, SelectIn, Wait, SelectOut, Decide };
    struct Button {
        lyt::LayoutInstance inst;
        float x = 0, y = 0, scale = 1;
        Anim anim = Anim::Idle;
        float frame = 0;
        std::u16string label;
        lyt::Color labelTev[2];  // the label's colours as the layout authored them
        bool labelSaved = false;
        // A row (settings pages): the button stretched wide, its name on the left and its value(s)
        // on the right, in text panes cloned from the label (see makeRow).
        float halfW = 197, halfH = 43;  // hit box, layout units before `scale`
        float body = 0;                 // text area width (label pane units), 0: not a row
        std::string rowKey;             // what setRow last laid out
    };

    MenuAction activate(int index, LauncherSettings& settings);
    void select(std::vector<Button>& buttons, int& sel, int next);
    void startPage(Page p, const LauncherSettings& settings);
    void stepButton(Button& b, bool selected, float frames);
    void labels(const LauncherSettings& settings);
    void controlLabels(const LauncherSettings& settings);
    MenuAction updateControls(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames);
    bool hit(const Button& b, float lx, float ly) const;
    void scanWarps();
    void warpLabels();
    MenuAction updateWarp(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames);
    void gameplayLabels(const LauncherSettings& settings);
    MenuAction updateGameplay(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames);
    void listCharacters();
    void characterLabels(const LauncherSettings& settings);
    MenuAction updateCharacters(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames);
    void modLabels();
    MenuAction updateMods(const MenuInput& in, LauncherSettings& settings, float lx, float ly, float frames);
    void makeRow(Button& b, float centre);
    void setRow(Button& b, const std::string& name, const std::string& value = {}, const std::string& value2 = {});
    void setHelp(const std::string& text);
    void setHeader(bool show);
    void updateHelp(const LauncherSettings& settings);
    // List pages (Controls, Gameplay, Debug Warp): the mouse wheel and clicks on the scroll bar move
    // the first visible row; the selection stays on screen.
    void scrollList(const MenuInput& in, float lx, float ly, int total, int& top, int& sel);
    bool scrollTrack(int total, float& x, float& yTop, float& yBottom) const;

    Page mPage = Page::Main;
    int mSel = 0;
    int mSettingsSel = 0;
    int mControlSel = 0, mControlTop = 0;  // selected row, first visible row
    bool mCapturing = false;               // waiting for the new key or button
    std::string mComingSoon;
    struct WarpEntry {
        std::string stage, name;
        std::vector<int> missions;  // scenario numbers of the missions that can be started directly
    };
    std::filesystem::path mFiles;      // the disc's files folder
    std::vector<WarpEntry> mWarps;     // every galaxy on the disc, read when the page first opens
    int mWarpSel = 0, mWarpTop = 0, mWarpPick = 1;  // selected row, first visible row, mission
    int mGameplaySel = 0, mGameplayTop = 0;         // Settings > Gameplay: selected row, first visible row
    std::vector<int> gameplayRows() const;           // Settings > Gameplay: the options with a row now, in order (Back follows them)
    int mCharacterSel = 0, mCharacterTop = 0;       // the character list: selected row, first visible row
    int mPickedCharacter = 0;                       // the character picked
    int mCoopTab = 0;                               // after MenuAction::OnlineCoop: 0 host, 1 join
    std::vector<int> mCharRows;                     // the characters offered, by row
    std::filesystem::path mMods;                    // the player's mods folder (Wario's and Waluigi's models)
    std::vector<ModFolder> mModList;                // Settings > Mods: the mod folders, in order
    int mModSel = 0, mModTop = 0;                   // its selected row, first visible row
    bool mModsChanged = false;                      // a mod turned on or off or moved: applies at the next start
    std::string mWarpStage;
    int mWarpMission = 1;
    int mAnimTicks = 0;

    // layout path
    std::unique_ptr<lyt::Renderer> mLr;
    lyt::ResourceCache mRes;
    std::shared_ptr<DiscArchive> mPauseArc, mInfoArc;
    std::vector<Button> mMain, mSettings, mControls;
    Button mOk;                   // the dialog's button (SysInfoWindow "Left")
    Button mBack;                 // shown over the game's file list
    bool mBackShown = false, mBackDecided = false;
    float mBackT = 0;
    lyt::View mBackView;
    Button mPauseBtn, mCharBtn;   // "Settings" and "Mario / Luigi", shown over the game's pause menu
    bool mPauseCharacter = true;  // ... the latter only when asked
    bool mPauseShown = false;
    int mPauseDecided = 0;        // the button being decided (1 Settings, 2 Mario / Luigi)
    float mPauseT = 0;
    lyt::View mPauseView;
    std::shared_ptr<DiscArchive> mPointerArc;
    lyt::LayoutInstance mHand;    // DPDPointer: the game's pointer, for its hand drawn over our buttons
    bool mHandOk = false, mHandShown = false;
    float mHandX = 0, mHandY = 0; // layout units
    bool mOverlay = false;        // the Settings pages are open over the paused game
    lyt::LayoutInstance mDialog;  // SysInfoWindow: dim backdrop, window, message
    float mDialogAlpha = 0;
    std::string mHelp;            // the explanation line at the bottom of the window
    bool mHeaderShown = false;    // the Controls page's column titles
    int mPending = -1;  // button being "decided" (its animation plays before the action)
    float mPendingT = 0;
    lyt::View mView;
    bool mWasOpen = false;
};

}  // namespace g2c
