#pragma once

namespace g2c {

// Asks the OS to treat this process as foreground work for its whole life: no efficiency-mode
// throttling and no move to efficiency cores when the window is unfocused, minimized or absent.
void hostPerfInit();

}  // namespace g2c
