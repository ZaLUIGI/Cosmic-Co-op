#pragma once

// Function names/addresses for SB4E01 (SMG-CosmicCoop/data/sb4e01_symbols.txt, decomp metadata).

#include "memory.hpp"

#include <string>
#include <unordered_map>
#include <vector>

namespace g2c {

struct FuncSym {
    u32 addr;
    u32 size;
    std::string name;
};

class SymbolTable {
public:
    bool load(const std::string& path);

    // 0 if unknown.
    u32 addressOf(const std::string& name) const;

    // Function containing addr, or nullptr.
    const FuncSym* containing(u32 addr) const;

    // "name+0xOFF" or "0xADDR".
    std::string describe(u32 addr) const;

    std::size_t size() const { return mFuncs.size(); }

private:
    std::vector<FuncSym> mFuncs;  // sorted by address
    std::unordered_map<std::string, u32> mByName;
};

}  // namespace g2c
