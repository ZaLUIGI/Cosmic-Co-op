#include "save_picker.hpp"

#include <algorithm>
#include <cstdio>
#include <cstring>

namespace g2c {

namespace {

constexpr ImU32 kVeil = IM_COL32(0, 10, 40, 150);
constexpr ImU32 kPanel = IM_COL32(12, 26, 66, 238);
constexpr ImU32 kPanelEdge = IM_COL32(90, 160, 235, 255);
constexpr ImU32 kInk = IM_COL32(235, 242, 255, 255);
constexpr ImU32 kMuted = IM_COL32(160, 185, 225, 255);
constexpr ImU32 kGood = IM_COL32(120, 230, 140, 255);
constexpr ImU32 kBad = IM_COL32(255, 130, 120, 255);
constexpr ImU32 kStar = IM_COL32(255, 220, 70, 255);
constexpr ImU32 kGreen = IM_COL32(110, 230, 120, 255);

ImFont* gFont = nullptr;

}  // namespace

ImU32 menuMutedColour() { return kMuted; }
ImU32 menuGoodColour() { return kGood; }
ImU32 menuBadColour() { return kBad; }
void setMenuPanelFont(ImFont* font) { gFont = font; }
ImFont* menuPanelFont() { return gFont; }

void beginMenuPanel(const char* id, ImVec2 g0, ImVec2 g1, ImVec2 base, float& ui, float& fs, ImVec2& size) {
    const float W = g1.x - g0.x, H = g1.y - g0.y;
    ui = std::clamp(H / 456.0f, 0.75f, 3.0f);
    size = ImVec2(std::min(W * 0.9f, base.x * ui), std::min(H * 0.94f, base.y * ui));
    const ImVec2 pos(g0.x + (W - size.x) * 0.5f, g0.y + (H - size.y) * 0.5f);
    // a veil over the menu behind (a window of its own, drawn first)
    ImGui::SetNextWindowPos(g0);
    ImGui::SetNextWindowSize(ImVec2(W, H));
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 0);
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kVeil));
    ImGui::Begin((std::string("##veil") + id).c_str(), nullptr,
                 ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings | ImGuiWindowFlags_NoFocusOnAppearing | ImGuiWindowFlags_NoNav);
    ImGui::End();
    ImGui::PopStyleColor();
    ImGui::PopStyleVar();

    ImGui::SetNextWindowPos(pos);
    ImGui::SetNextWindowSize(size);
    ImGui::SetNextWindowFocus();
    ImGui::PushStyleVar(ImGuiStyleVar_WindowRounding, 14 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowBorderSize, 2 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_WindowPadding, ImVec2(18 * ui, 14 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_FrameRounding, 8 * ui);
    ImGui::PushStyleVar(ImGuiStyleVar_FramePadding, ImVec2(10 * ui, 6 * ui));
    ImGui::PushStyleVar(ImGuiStyleVar_ItemSpacing, ImVec2(10 * ui, 8 * ui));
    ImGui::PushStyleColor(ImGuiCol_WindowBg, ImGui::ColorConvertU32ToFloat4(kPanel));
    ImGui::PushStyleColor(ImGuiCol_Border, ImGui::ColorConvertU32ToFloat4(kPanelEdge));
    ImGui::PushStyleColor(ImGuiCol_Text, ImGui::ColorConvertU32ToFloat4(kInk));
    ImGui::PushStyleColor(ImGuiCol_FrameBg, ImVec4(1, 1, 1, 0.10f));
    ImGui::PushStyleColor(ImGuiCol_Button, ImVec4(1, 1, 1, 0.92f));
    ImGui::PushStyleColor(ImGuiCol_ButtonHovered, ImVec4(0.80f, 0.92f, 1.0f, 1.0f));
    ImGui::PushStyleColor(ImGuiCol_ButtonActive, ImVec4(0.60f, 0.82f, 1.0f, 1.0f));
    ImGui::Begin(id, nullptr, ImGuiWindowFlags_NoDecoration | ImGuiWindowFlags_NoMove | ImGuiWindowFlags_NoSavedSettings);
    if (gFont) ImGui::PushFont(gFont);
    fs = gFont ? ui * 15.0f / gFont->FontSize : ui;  // body text 15 px at 456 lines
    ImGui::SetWindowFontScale(fs);
}

void endMenuPanel() {
    if (gFont) ImGui::PopFont();
    ImGui::End();
    ImGui::PopStyleColor(7);
    ImGui::PopStyleVar(6);
}

bool menuPanelButton(const char* label, float w) {
    ImGui::PushStyleColor(ImGuiCol_Text, IM_COL32(25, 55, 110, 255));
    const bool r = ImGui::Button(label, ImVec2(w, 0));
    ImGui::PopStyleColor();
    return r;
}

void SaveList::imported(const std::vector<std::string>& ids, const std::string& err, std::string& selected) {
    mDirty = true;
    if (!ids.empty()) {
        selected = ids.front();
        mMessage = "Imported " + std::to_string(ids.size()) + (ids.size() == 1 ? " save." : " saves.");
    } else {
        mMessage = "Not imported: " + err;
    }
}

bool SaveList::draw(SaveProfiles& profiles, std::string& selected, float ui, float height, bool compact) {
    const std::string before = selected;
    // re-read now and then (an in-game save changes the stars and the time)
    if (mDirty || ImGui::GetTime() - mListedAt > 2.0) {
        mProfiles = profiles.list();
        mListedAt = ImGui::GetTime(), mDirty = false;
    }
    if (mProfiles.empty()) {
        std::string err;
        if (!profiles.create("Save 1", false, err).empty()) mProfiles = profiles.list();
    }
    if (!mProfiles.empty() && std::none_of(mProfiles.begin(), mProfiles.end(), [&](const SaveProfile& p) { return p.id == selected; })) selected = mProfiles.front().id;
    const SaveProfile* cur = nullptr;
    for (const SaveProfile& p : mProfiles)
        if (p.id == selected) cur = &p;

    const float rowsH = std::max(60 * ui, height - ImGui::GetFrameHeightWithSpacing() * 2 - 4 * ui);
    const float W = ImGui::GetContentRegionAvail().x;
    if (mMode == Mode::List || mMode == Mode::ConfirmDelete) {
        ImGui::BeginChild("##profiles", ImVec2(0, rowsH), ImGuiChildFlags_Borders);
        const float rowH = ImGui::GetTextLineHeight() * (compact ? 1 : 2) + (compact ? 6 : 10) * ui;
        for (const SaveProfile& p : mProfiles) {
            ImGui::PushID(p.id.c_str());
            const ImVec2 at = ImGui::GetCursorScreenPos();
            if (ImGui::Selectable("##row", p.id == selected, ImGuiSelectableFlags_None, ImVec2(0, rowH))) selected = p.id, mMode = Mode::List;
            ImDrawList* dl = ImGui::GetWindowDrawList();
            const float x = at.x + 8 * ui, line = ImGui::GetTextLineHeight();
            dl->AddText(ImVec2(x, at.y + (compact ? 3 : 4) * ui), IM_COL32(235, 242, 255, 255), p.name.c_str());
            // compact: the stars in a second column of the same line
            const ImVec2 starsAt = compact ? ImVec2(at.x + ImGui::GetContentRegionAvail().x * 0.45f, at.y + 3 * ui) : ImVec2(x, at.y + 6 * ui + line);
            char stars[64];
            if (!p.started) std::snprintf(stars, sizeof stars, "New game%s", p.skipPrologue ? " (starts on Starship Mario)" : "");
            else std::snprintf(stars, sizeof stars, "%d Power Star%s", p.stars, p.stars == 1 ? "" : "s");
            dl->AddText(starsAt, p.started ? kStar : kMuted, stars);
            if (p.started && p.greenStars > 0) {
                char green[32];
                std::snprintf(green, sizeof green, "  %d Green", p.greenStars);
                dl->AddText(ImVec2(starsAt.x + ImGui::CalcTextSize(stars).x, starsAt.y), kGreen, green);
            }
            const std::string when = describeLastPlayed(p.lastPlayed);
            const float ww = ImGui::CalcTextSize(when.c_str()).x;
            dl->AddText(ImVec2(at.x + ImGui::GetContentRegionAvail().x - ww - 8 * ui, at.y + (compact ? 3 : 4) * ui), kMuted, when.c_str());
            ImGui::PopID();
        }
        ImGui::EndChild();
    }
    if (mMode == Mode::New || mMode == Mode::Rename) {
        ImGui::BeginChild("##edit", ImVec2(0, rowsH), ImGuiChildFlags_Borders);
        ImGui::TextUnformatted(mMode == Mode::New ? "New save" : "Rename");
        ImGui::SetNextItemWidth(W - 40 * ui);
        if (mFocus) ImGui::SetKeyboardFocusHere(), mFocus = false;
        const bool enter = ImGui::InputText("##name", mName, sizeof mName, ImGuiInputTextFlags_EnterReturnsTrue);
        if (mMode == Mode::New) ImGui::Checkbox("Start on Starship Mario (skip the prologue)", &mSkipPrologue);
        bool ok = menuPanelButton(mMode == Mode::New ? "Create" : "Rename", 120 * ui) || enter;
        ImGui::SameLine();
        if (menuPanelButton("Cancel", 110 * ui) || ImGui::IsKeyPressed(ImGuiKey_Escape)) mMode = Mode::List, ok = false;
        if (ok) {
            std::string err;
            if (mMode == Mode::New) {
                const std::string id = profiles.create(mName, mSkipPrologue, err);
                if (!id.empty()) selected = id, mMessage.clear();
                else mMessage = "Not created: " + err;
            } else if (cur && !profiles.rename(cur->id, mName)) {
                mMessage = "Type a name.";
            }
            mMode = Mode::List, mDirty = true;
        }
        ImGui::EndChild();
    }
    // the buttons
    const float bw = (W - 4 * ImGui::GetStyle().ItemSpacing.x) / 5;
    if (mMode == Mode::ConfirmDelete && cur) {
        ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kBad), "Delete \"%s\"? (kept in saves/backups/deleted)", cur->name.c_str());
        if (menuPanelButton("Delete", 120 * ui)) {
            std::string err;
            if (!profiles.remove(cur->id, err)) mMessage = "Not deleted: " + err;
            else selected.clear(), mMessage.clear();
            mMode = Mode::List, mDirty = true;
        }
        ImGui::SameLine();
        if (menuPanelButton("Keep it", 120 * ui) || ImGui::IsKeyPressed(ImGuiKey_Escape)) mMode = Mode::List;
    } else if (mMode == Mode::List) {
        if (menuPanelButton("+ New Save", bw)) {
            std::snprintf(mName, sizeof mName, "Save %d", static_cast<int>(mProfiles.size()) + 1);
            mSkipPrologue = false, mMode = Mode::New, mFocus = true;
        }
        ImGui::SameLine();
        ImGui::BeginDisabled(!cur);
        if (menuPanelButton("Duplicate", bw) && cur) {
            std::string err;
            const std::string id = profiles.duplicate(cur->id, err);
            if (!id.empty()) selected = id;
            else mMessage = "Not copied: " + err;
            mDirty = true;
        }
        ImGui::SameLine();
        if (menuPanelButton("Rename", bw) && cur) std::snprintf(mName, sizeof mName, "%s", cur->name.c_str()), mMode = Mode::Rename, mFocus = true;
        ImGui::SameLine();
        if (menuPanelButton("Delete", bw) && cur) mMode = Mode::ConfirmDelete;
        ImGui::EndDisabled();
        ImGui::SameLine();
        if (menuPanelButton("Import...", bw)) mImport = true;
    }
    if (!mMessage.empty()) ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "%s", mMessage.c_str());
    return selected != before;
}

SavePicker::Result SavePicker::frame(const MenuInput& in, SaveProfiles& profiles, std::string& selected, ImVec2 g0, ImVec2 g1) {
    if (!mOpen) return Result::None;
    float ui = 1, fs = 1;
    ImVec2 size;
    beginMenuPanel("Play Solo##saves", g0, g1, ImVec2(560, 430), ui, fs, size);
    ImGui::SetWindowFontScale(fs * 1.5f);
    ImGui::TextUnformatted("Play Solo");
    ImGui::SetWindowFontScale(fs);
    ImGui::TextColored(ImGui::ColorConvertU32ToFloat4(kMuted), "Pick a save. The game starts in it straight away.");
    ImGui::Separator();
    const float listH = ImGui::GetContentRegionAvail().y - ImGui::GetFrameHeightWithSpacing() - 10 * ui;
    list.draw(profiles, selected, ui, listH);
    ImGui::Separator();
    Result r = Result::None;
    ImGui::BeginDisabled(selected.empty() || list.editing());
    if (menuPanelButton("Play", 150 * ui) || (in.confirm && !ImGui::GetIO().WantTextInput && !list.editing())) r = Result::Play;
    ImGui::EndDisabled();
    ImGui::SameLine();
    if (menuPanelButton("Classic File Select", 210 * ui)) r = Result::ClassicFileSelect;
    ImGui::SameLine(size.x - 18 * ui - 110 * ui);
    if (menuPanelButton("Back", 110 * ui) || (!list.editing() && ((in.back && !ImGui::GetIO().WantTextInput) || ImGui::IsKeyPressed(ImGuiKey_Escape)))) r = Result::Closed;
    endMenuPanel();
    if (r != Result::None) mOpen = false;
    return r;
}

}  // namespace g2c
