#pragma once

// Disc file overrides ("patch roots"). A patch root is a host folder laid out like the disc's
// files/ tree; a file found there replaces the disc file with the same path, without touching the
// user's game folder. The game finds files through the FST (copied to MEM1 at boot) and reads them
// through /dev/di by disc offset, so an override rewrites the FST entry (new size, and a fresh
// disc offset past the end of the disc so a larger file cannot overlap its neighbour) and the
// DI device maps that offset to the override file.

#include "memory.hpp"

#include <filesystem>
#include <functional>
#include <string>
#include <vector>

namespace g2c {

// Calls fn(index, path relative to files/ with '/' separators, offset word (disc offset >> 2), size)
// for every file entry of an FST image.
void walkFst(const std::vector<u8>& fst, const std::function<void(u32 index, const std::string& rel, u32 offWord, u32 size)>& fn);

// Host path that serves disc file `rel`: the last patch root that has it, else gameData/files/rel.
std::filesystem::path discHostPath(const std::filesystem::path& gameData, const std::vector<std::filesystem::path>& patchRoots,
                                   const std::string& rel);

// Adds an FST entry for every file of a patch root that the disc doesn't have, in a folder the disc
// has (new models in mods/ObjectData/, for example), so the game can find it; patchFst then gives it
// its disc offset and size. Returns the relative paths added.
std::vector<std::string> addFstFiles(std::vector<u8>& fst, const std::vector<std::filesystem::path>& patchRoots);

// Rewrites the FST for every file present in a patch root. Returns the relative paths overridden.
std::vector<std::string> patchFst(std::vector<u8>& fst, const std::vector<std::filesystem::path>& patchRoots);

}  // namespace g2c
