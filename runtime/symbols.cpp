#include "symbols.hpp"

#include <algorithm>
#include <cstdio>
#include <fstream>
#include <sstream>

namespace g2c {

bool SymbolTable::load(const std::string& path) {
    std::ifstream f(path);
    if (!f) {
        return false;
    }
    mFuncs.clear();
    mByName.clear();
    std::string line;
    while (std::getline(f, line)) {
        if (line.empty() || line[0] == '#') {
            continue;
        }
        std::istringstream in(line);
        std::string a, s, name;
        if (!(in >> a >> s)) {
            continue;
        }
        std::getline(in, name);
        if (!name.empty() && name[0] == ' ') {
            name.erase(0, 1);
        }
        FuncSym fs{static_cast<u32>(std::stoul(a, nullptr, 16)), static_cast<u32>(std::stoul(s, nullptr, 16)), name};
        mByName.emplace(fs.name, fs.addr);
        mFuncs.push_back(std::move(fs));
    }
    std::sort(mFuncs.begin(), mFuncs.end(), [](const FuncSym& x, const FuncSym& y) { return x.addr < y.addr; });
    return !mFuncs.empty();
}

u32 SymbolTable::addressOf(const std::string& name) const {
    auto it = mByName.find(name);
    return it == mByName.end() ? 0 : it->second;
}

const FuncSym* SymbolTable::containing(u32 addr) const {
    auto it = std::upper_bound(mFuncs.begin(), mFuncs.end(), addr, [](u32 v, const FuncSym& s) { return v < s.addr; });
    if (it == mFuncs.begin()) {
        return nullptr;
    }
    --it;
    return addr < it->addr + it->size ? &*it : nullptr;
}

std::string SymbolTable::describe(u32 addr) const {
    char buf[32];
    if (const FuncSym* s = containing(addr)) {
        std::snprintf(buf, sizeof(buf), "+0x%X", addr - s->addr);
        return s->name + buf;
    }
    std::snprintf(buf, sizeof(buf), "0x%08X", addr);
    return buf;
}

}  // namespace g2c
