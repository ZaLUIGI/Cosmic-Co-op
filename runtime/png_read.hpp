#pragma once

// Minimal dependency-free PNG reader for texture packs (mods/textures). Non-interlaced PNGs at
// 8 or 16 bits per channel (16 keeps the high byte), and palette PNGs at 1, 2, 4 or 8 bits:
// grey, grey + alpha, RGB, RGBA and palette (with tRNS alpha). Pixels come out as RGBA8 in the
// same packing writePng takes (R in the low byte).

#include "memory.hpp"

#include <string>
#include <vector>

namespace g2c {

// Reads the PNG at `path`. False (and `err` says why) if it can't be read or is a kind not
// handled (interlaced, or a bit depth PNG doesn't allow).
bool readPng(const std::string& path, u32& w, u32& h, std::vector<u32>& rgba, std::string* err = nullptr);

// The same from bytes in memory.
bool decodePng(const std::vector<u8>& file, u32& w, u32& h, std::vector<u32>& rgba, std::string* err = nullptr);

}  // namespace g2c
