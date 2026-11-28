#pragma once

// The save profiles list (save_profiles.hpp): each profile's name, Power Stars (Green Stars) and
// when it was last played, with New Save (a name, and "Start on Starship Mario (skip the
// prologue)"), Duplicate, Rename, Delete (asked first) and Import Dolphin GameData.bin.
// SaveList is the list itself, drawn inside a page; Play Solo's page (SavePicker) and Host
// Co-op's (CoopPanel) both show it. Drawn with ImGui like the co-op pages.

#include "launcher_settings.hpp"
#include "save_profiles.hpp"
#include "title_menu.hpp"

#include <imgui.h>

#include <string>
#include <vector>

namespace g2c {

class SaveList {
public:
    // The list and its buttons in the current ImGui window, `height` points tall (scrolls past it).
    // `selected` is the chosen profile's id: kept valid (the first profile, or a new one made
    // when there is none). `ui` is the page's scale; `compact`: one line per profile. Returns true
    // when `selected` changed.
    bool draw(SaveProfiles& profiles, std::string& selected, float ui, float height, bool compact = false);
    // Import was pressed: the frontend opens a file dialog, then calls imported().
    bool takeImport() {
        const bool r = mImport;
        mImport = false;
        return r;
    }
    void imported(const std::vector<std::string>& ids, const std::string& err, std::string& selected);
    void refresh() { mDirty = true; }
    bool editing() const { return mMode != Mode::List; }  // a name is being typed or a delete confirmed

private:
    enum class Mode { List, New, Rename, ConfirmDelete };
    Mode mMode = Mode::List;
    char mName[48] = {};
    bool mSkipPrologue = false;
    bool mFocus = false;
    bool mImport = false;
    bool mDirty = true;
    double mListedAt = 0;
    std::vector<SaveProfile> mProfiles;
    std::string mMessage;
};

// Play Solo with save profiles: the list, then Play (or the game's own file select).
class SavePicker {
public:
    enum class Result { None, Play, ClassicFileSelect, Closed };
    void open() { mOpen = true; }
    void close() { mOpen = false; }
    bool isOpen() const { return mOpen; }
    // `selected` is settings.lastProfile's id; Play returns with it set.
    Result frame(const MenuInput& in, SaveProfiles& profiles, std::string& selected, ImVec2 g0, ImVec2 g1);
    SaveList list;

private:
    bool mOpen = false;
};

// The pages' look (the pause menu's white buttons with a blue edge over a night-blue veil), shared
// with coop_panel.cpp: the veil and the panel window (`base` its size at 456 lines, fitted into the
// game view [g0, g1]), ended by endMenuPanel(); `ui` the scale, `fs` the text scale, `size` the panel's.
void beginMenuPanel(const char* id, ImVec2 g0, ImVec2 g1, ImVec2 base, float& ui, float& fs, ImVec2& size);
void endMenuPanel();
bool menuPanelButton(const char* label, float w);
ImU32 menuMutedColour();
ImU32 menuGoodColour();
ImU32 menuBadColour();
void setMenuPanelFont(ImFont* font);
ImFont* menuPanelFont();

}  // namespace g2c
