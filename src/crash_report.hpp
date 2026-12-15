#pragma once

// Crash reports, for testers to send. Each crash gets its own folder,
// <exe folder>/crash_reports/crash_YYYYMMDD_HHMMSS/, with report.txt:
//   - the build (its git hash, "Early Beta"), the hardware (CPU, Windows version, graphics backend,
//     every GPU with its driver version, the window size);
//   - the game's state (stage, mission, solo / host / guest, character, power-up, players);
//   - what stopped it: for the game's own CPU halting (a guest memory fault...), the PC, LR, every
//     register, the nearest symbol and the call stack; for Galaxy2Coop itself crashing (an access
//     violation or any other unhandled exception), the exception and the native stack as offsets
//     in Galaxy2Coop.exe (tools/symbolize_crash.py names them from the linker's map file), plus a
//     minidump (crash.dmp);
//   - the last 200 lines of the log (co-op, boss and bubble events among them).
// A message box then shows the folder, so the tester knows what to send. Windows for the native
// crash and the hardware details; the rest everywhere.

#include <filesystem>
#include <functional>
#include <string>
#include <vector>

namespace g2c {

// Native crashes caught from now on (Windows: SetUnhandledExceptionFilter). `dir` is the old place for
// them; reports now go to the exe folder's crash_reports (falls back to `dir` if that can't be written).
void installCrashReport(const std::filesystem::path& dir);

// What the report says about the game, asked when a crash happens (a few lines: stage, mission, co-op
// role, character, power-up, players), and the graphics backend's name and the window size.
void setCrashGameState(std::function<std::string()> describe);
void setCrashGraphics(const std::string& backend, int width, int height);

// The last log lines the report includes (the log's own copy is fed here as lines are taken).
// (`noWait`: skipped if the lines are in use, for a line written while something is going wrong.)
void crashLogLine(const std::string& line, bool noWait = false);

// Writes a report folder for a stop that isn't a native crash (the guest CPU halting): `title` one line,
// `details` the halt's own information. Returns report.txt's path (empty if nothing could be written).
std::filesystem::path writeCrashReport(const std::string& title, const std::string& details);

// The message box naming the report (and the log lines to send with it).
// The machine, as a crash report's header has it: CPU (name, maker, instruction sets), RAM, Windows
// version, every graphics card with its driver version. One thing per line.
std::string systemInfo();
void showCrashReportMessage(const std::string& title, const std::filesystem::path& report);

// The build's label ("Early Beta (<hash>)"), and its hash alone.
const char* buildLabel();
const char* buildHash();

}  // namespace g2c
