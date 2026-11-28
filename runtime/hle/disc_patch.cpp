#include "disc_patch.hpp"

#include <algorithm>
#include <functional>
#include <system_error>

namespace fs = std::filesystem;

namespace g2c {

namespace {

u32 be32(const std::vector<u8>& b, std::size_t o) {
    return (u32(b[o]) << 24) | (u32(b[o + 1]) << 16) | (u32(b[o + 2]) << 8) | u32(b[o + 3]);
}
void put32(std::vector<u8>& b, std::size_t o, u32 v) {
    b[o] = static_cast<u8>(v >> 24), b[o + 1] = static_cast<u8>(v >> 16), b[o + 2] = static_cast<u8>(v >> 8), b[o + 3] = static_cast<u8>(v);
}

}  // namespace

void walkFst(const std::vector<u8>& fst, const std::function<void(u32, const std::string&, u32, u32)>& fn) {
    if (fst.size() < 12) return;
    const u32 count = be32(fst, 8);
    const std::size_t strs = static_cast<std::size_t>(count) * 12;
    if (strs > fst.size()) return;
    // Directory stack: (end index, path prefix).
    std::vector<std::pair<u32, std::string>> stack{{count, ""}};
    for (u32 i = 1; i < count; i++) {
        while (stack.size() > 1 && i >= stack.back().first) stack.pop_back();
        const u32 w0 = be32(fst, i * 12);
        const std::size_t nameAt = strs + (w0 & 0xFFFFFF);
        if (nameAt >= fst.size()) continue;
        const char* p = reinterpret_cast<const char*>(&fst[nameAt]);
        const std::string name(p, strnlen(p, fst.size() - nameAt));
        if (w0 >> 24) {
            stack.push_back({be32(fst, i * 12 + 8), stack.back().second + name + "/"});
        } else {
            fn(i, stack.back().second + name, be32(fst, i * 12 + 4), be32(fst, i * 12 + 8));
        }
    }
}

fs::path discHostPath(const fs::path& gameData, const std::vector<fs::path>& patchRoots, const std::string& rel) {
    std::error_code ec;
    for (auto it = patchRoots.rbegin(); it != patchRoots.rend(); ++it) {
        const fs::path p = *it / fs::path(rel);
        if (fs::is_regular_file(p, ec)) return p;
    }
    return gameData / "files" / fs::path(rel);
}

std::vector<std::string> addFstFiles(std::vector<u8>& fst, const std::vector<fs::path>& patchRoots) {
    std::vector<std::string> added;
    if (patchRoots.empty() || fst.size() < 12) return added;
    // The FST as a tree: entry 0 is the root folder; a folder's entries follow it up to its end index.
    struct Node {
        std::string name;
        bool dir = false;
        u32 off = 0, size = 0;  // files
        std::vector<int> kids;
    };
    std::vector<Node> nodes;
    const u32 count = be32(fst, 8);
    const std::size_t strs = static_cast<std::size_t>(count) * 12;
    if (strs > fst.size()) return added;
    nodes.resize(count);
    nodes[0].dir = true;
    std::vector<std::pair<u32, int>> stack{{count, 0}};  // (end index, folder node)
    for (u32 i = 1; i < count; i++) {
        while (stack.size() > 1 && i >= stack.back().first) stack.pop_back();
        const u32 w0 = be32(fst, i * 12);
        const std::size_t nameAt = strs + (w0 & 0xFFFFFF);
        if (nameAt >= fst.size()) return added;
        const char* p = reinterpret_cast<const char*>(&fst[nameAt]);
        nodes[i].name.assign(p, strnlen(p, fst.size() - nameAt));
        nodes[i].dir = (w0 >> 24) != 0;
        nodes[stack.back().second].kids.push_back(static_cast<int>(i));
        if (nodes[i].dir) stack.push_back({be32(fst, i * 12 + 8), static_cast<int>(i)});
        else nodes[i].off = be32(fst, i * 12 + 4), nodes[i].size = be32(fst, i * 12 + 8);
    }
    // Files of the patch roots in folders the disc has, missing from them.
    std::error_code ec;
    std::function<void(int, const fs::path&, const std::string&)> scan = [&](int dirNode, const fs::path& hostDir, const std::string& rel) {
        for (const auto& e : fs::directory_iterator(hostDir, ec)) {
            const std::string name = e.path().filename().string();
            int found = -1;
            for (int k : nodes[dirNode].kids)
                if (nodes[k].name == name) found = k;
            if (e.is_directory(ec)) {
                if (found >= 0 && nodes[found].dir) scan(found, e.path(), rel + name + "/");
            } else if (found < 0 && e.is_regular_file(ec)) {
                Node n;
                n.name = name;
                nodes.push_back(n);
                nodes[dirNode].kids.push_back(static_cast<int>(nodes.size()) - 1);
                added.push_back(rel + name);
            }
        }
    };
    for (const fs::path& root : patchRoots)
        if (fs::is_directory(root, ec)) scan(0, root, "");
    if (added.empty()) return added;
    // Written again in tree order.
    std::vector<u8> table, names;
    std::function<void(int, u32)> emit = [&](int n, u32 parent) {
        const u32 index = static_cast<u32>(table.size() / 12);
        table.resize(table.size() + 12);
        const u32 nameOff = n == 0 ? 0 : static_cast<u32>(names.size());
        if (n != 0) names.insert(names.end(), nodes[n].name.begin(), nodes[n].name.end()), names.push_back(0);
        if (nodes[n].dir) {
            for (int k : nodes[n].kids) emit(k, index);
            put32(table, index * 12, 0x01000000u | nameOff);
            put32(table, index * 12 + 4, parent);
            put32(table, index * 12 + 8, static_cast<u32>(table.size() / 12));
        } else {
            put32(table, index * 12, nameOff);
            put32(table, index * 12 + 4, nodes[n].off);
            put32(table, index * 12 + 8, nodes[n].size);
        }
    };
    emit(0, 0);
    if (names.empty()) names.push_back(0);
    fst = table;
    fst.insert(fst.end(), names.begin(), names.end());
    return added;
}

std::vector<std::string> patchFst(std::vector<u8>& fst, const std::vector<fs::path>& patchRoots) {
    std::vector<std::string> applied;
    if (patchRoots.empty()) return applied;
    // First free disc offset past every file on the disc (32 KiB aligned).
    u64 end = 0;
    walkFst(fst, [&](u32, const std::string&, u32 offWord, u32 size) { end = std::max(end, (u64(offWord) << 2) + size); });
    end = (end + 0x7FFF) & ~u64(0x7FFF);
    std::error_code ec;
    walkFst(fst, [&](u32 index, const std::string& rel, u32, u32) {
        for (auto it = patchRoots.rbegin(); it != patchRoots.rend(); ++it) {
            const fs::path p = *it / fs::path(rel);
            if (!fs::is_regular_file(p, ec)) continue;
            const u64 size = fs::file_size(p, ec);
            if (ec || size == 0 || size > 0xFFFFFFFFu || (end >> 2) > 0xFFFFFFFFu) break;
            put32(fst, index * 12 + 4, static_cast<u32>(end >> 2));
            put32(fst, index * 12 + 8, static_cast<u32>(size));
            end = (end + size + 0x7FFF) & ~u64(0x7FFF);
            applied.push_back(rel);
            break;
        }
    });
    return applied;
}

}  // namespace g2c
