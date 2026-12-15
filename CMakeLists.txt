cmake_minimum_required(VERSION 3.24)
project(Galaxy2Coop LANGUAGES C CXX)

# The MSVC runtime is linked into the executable, so players need no Visual C++ redistributable.
# Everything (SDL, imgui, zstd) is built from source here, so all of it follows.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

# ---------------------------------------------------------------- options
set(G2C_DOL "${CMAKE_CURRENT_SOURCE_DIR}/bin/game_data/sys/main.dol" CACHE FILEPATH
    "Path to YOUR OWN SMG2 (SB4E01) main.dol; lifted at build time, never committed")
set(G2C_LIFT_UNITS "MSL_C,Runtime" CACHE STRING
    "Unit prefixes (from config/SB4E01/splits.txt) to lift, or ALL for the whole executable")
set(G2C_LIFT_ALSO "strlen" CACHE STRING "Extra function names to lift (comma-separated)")
set(G2C_SHARDS 8 CACHE STRING "Number of generated C++ shards")

# The decomp's symbol and split lists (copied from garigari's config/SB4E01), for the lifter only.
set(G2C_SYMBOLS "${CMAKE_CURRENT_SOURCE_DIR}/data/decomp/symbols.txt")
set(G2C_SPLITS "${CMAKE_CURRENT_SOURCE_DIR}/data/decomp/splits.txt")

# ---------------------------------------------------------------- dependencies
include(FetchContent)
set(SDL_SHARED OFF CACHE BOOL "" FORCE)
set(SDL_STATIC ON CACHE BOOL "" FORCE)
set(SDL_TEST_LIBRARY OFF CACHE BOOL "" FORCE)
FetchContent_Declare(SDL3
    GIT_REPOSITORY https://github.com/libsdl-org/SDL.git
    GIT_TAG release-3.2.10
    GIT_SHALLOW TRUE)
FetchContent_Declare(imgui
    GIT_REPOSITORY https://github.com/ocornut/imgui.git
    GIT_TAG v1.91.9
    GIT_SHALLOW TRUE)
FetchContent_Declare(xbyak
    GIT_REPOSITORY https://github.com/herumi/xbyak.git
    GIT_TAG v7.07
    GIT_SHALLOW TRUE)
FetchContent_Declare(zstd
    GIT_REPOSITORY https://github.com/facebook/zstd.git
    GIT_TAG v1.5.6
    GIT_SHALLOW TRUE)
# ENet (UDP with reliable and unreliable channels) for online co-op, built from its sources.
FetchContent_Declare(enet
    GIT_REPOSITORY https://github.com/lsalzman/enet.git
    GIT_TAG v1.3.18
    GIT_SHALLOW TRUE)
FetchContent_GetProperties(enet)
if(NOT enet_POPULATED)
    FetchContent_Populate(enet)
endif()
add_library(g2c_enet STATIC
    ${enet_SOURCE_DIR}/callbacks.c ${enet_SOURCE_DIR}/compress.c ${enet_SOURCE_DIR}/host.c ${enet_SOURCE_DIR}/list.c
    ${enet_SOURCE_DIR}/packet.c ${enet_SOURCE_DIR}/peer.c ${enet_SOURCE_DIR}/protocol.c ${enet_SOURCE_DIR}/unix.c ${enet_SOURCE_DIR}/win32.c
    ${CMAKE_CURRENT_SOURCE_DIR}/runtime/enet_send_hook.c)
# ENet's one send of its datagrams (protocol.c) goes through runtime/enet_send_hook.c: online co-op
# sends the datagrams of guests that came through the room server to it instead (coop_net.cpp).
set_source_files_properties(${enet_SOURCE_DIR}/protocol.c PROPERTIES COMPILE_DEFINITIONS "enet_socket_send=g2c_enet_socket_send")
target_include_directories(g2c_enet PUBLIC "${enet_SOURCE_DIR}/include")
if(WIN32)
    target_link_libraries(g2c_enet PUBLIC ws2_32 winmm)
    target_compile_definitions(g2c_enet PRIVATE _WINSOCK_DEPRECATED_NO_WARNINGS _CRT_SECURE_NO_WARNINGS)
else()
    target_compile_definitions(g2c_enet PRIVATE HAS_SOCKLEN_T=1 HAS_FCNTL=1 HAS_POLL=1 HAS_GETADDRINFO=1 HAS_GETNAMEINFO=1 HAS_INET_PTON=1 HAS_INET_NTOP=1 HAS_MSGHDR_FLAGS=1)
endif()
FetchContent_GetProperties(zstd)
if(NOT zstd_POPULATED)
    FetchContent_Populate(zstd)
endif()
file(GLOB G2C_ZSTD_SRCS "${zstd_SOURCE_DIR}/lib/common/*.c" "${zstd_SOURCE_DIR}/lib/decompress/*.c")
add_library(g2c_zstd STATIC ${G2C_ZSTD_SRCS})
target_include_directories(g2c_zstd PUBLIC "${zstd_SOURCE_DIR}/lib")
target_compile_definitions(g2c_zstd PRIVATE ZSTD_DISABLE_ASM=1 ZSTD_LEGACY_SUPPORT=0)
FetchContent_GetProperties(xbyak)
if(NOT xbyak_POPULATED)
    FetchContent_Populate(xbyak)
endif()
FetchContent_GetProperties(SDL3)
if(NOT sdl3_POPULATED)
    FetchContent_Populate(SDL3)
endif()
# SDL 3.2.10's D3D12 backend loses descriptor tables when a descriptor heap overflows mid-bind;
# patch it (idempotent) before it is built. See tools/patch_sdl_d3d12.py.
find_package(Python3 COMPONENTS Interpreter REQUIRED)
execute_process(COMMAND ${Python3_EXECUTABLE} "${CMAKE_CURRENT_SOURCE_DIR}/tools/patch_sdl_d3d12.py" "${sdl3_SOURCE_DIR}"
                RESULT_VARIABLE G2C_SDL_PATCH_RESULT)
if(NOT G2C_SDL_PATCH_RESULT EQUAL 0)
    message(FATAL_ERROR "patching SDL failed")
endif()
# And its Vulkan backend: present semaphores per swapchain image, no defragmentation, waiting for
# the GPU under the submit lock (found with the Khronos validation layer). See tools/patch_sdl_vulkan.py.
execute_process(COMMAND ${Python3_EXECUTABLE} "${CMAKE_CURRENT_SOURCE_DIR}/tools/patch_sdl_vulkan.py" "${sdl3_SOURCE_DIR}"
                RESULT_VARIABLE G2C_SDL_VK_PATCH_RESULT)
if(NOT G2C_SDL_VK_PATCH_RESULT EQUAL 0)
    message(FATAL_ERROR "patching SDL's Vulkan backend failed")
endif()
add_subdirectory(${sdl3_SOURCE_DIR} ${sdl3_BINARY_DIR})
FetchContent_MakeAvailable(imgui)

add_library(imgui STATIC
    ${imgui_SOURCE_DIR}/imgui.cpp
    ${imgui_SOURCE_DIR}/imgui_demo.cpp
    ${imgui_SOURCE_DIR}/imgui_draw.cpp
    ${imgui_SOURCE_DIR}/imgui_tables.cpp
    ${imgui_SOURCE_DIR}/imgui_widgets.cpp
    ${imgui_SOURCE_DIR}/backends/imgui_impl_sdl3.cpp
    ${CMAKE_CURRENT_SOURCE_DIR}/third_party/imgui/imgui_impl_sdlgpu3.cpp)
target_include_directories(imgui PUBLIC ${imgui_SOURCE_DIR} ${imgui_SOURCE_DIR}/backends)
target_link_libraries(imgui PUBLIC SDL3::SDL3-static)

# ---------------------------------------------------------------- runtime
add_library(g2c_runtime STATIC
    runtime/dispatch.cpp
    runtime/dol.cpp
    runtime/machine.cpp
    runtime/qol_hooks.cpp
    runtime/characters.cpp
    runtime/coop_net.cpp
    runtime/coop_router.cpp
    tools/coop_relay/coop_relay.cpp
    runtime/coop_players.cpp
    runtime/coop_interact.cpp
    runtime/coop_bubble.cpp
    runtime/coop_party.cpp
    runtime/coop_world.cpp
    runtime/character_looks.cpp
    runtime/character_yoshi.cpp
    runtime/yoshi_probe.cpp
    runtime/character_icons.cpp
    runtime/png_read.cpp
    runtime/recolor.cpp
    runtime/voice_pack.cpp
    runtime/mods.cpp
    runtime/host_perf.cpp
    runtime/critical.cpp
    runtime/sampler.cpp
    runtime/hle/ios.cpp
    runtime/hle/disc_patch.cpp
    runtime/hle/dsp_mixer.cpp
    runtime/gx/worker.cpp
    runtime/gx/common.cpp
    runtime/gx/fifo.cpp
    runtime/gx/gpu_renderer.cpp
    runtime/gx/tev_specializer.cpp
    runtime/gx/soft_renderer.cpp
    runtime/gx/texture.cpp
    runtime/mmio.cpp
    runtime/symbols.cpp
    runtime/ppc/interpreter.cpp
    runtime/ppc/jit.cpp
    runtime/ppc/jit_test.cpp)
target_include_directories(g2c_runtime PUBLIC runtime ${xbyak_SOURCE_DIR})
target_link_libraries(g2c_runtime PUBLIC SDL3::SDL3-static g2c_enet)
# the room server built into the game (the standalone tool leaves this undefined)
set_source_files_properties(tools/coop_relay/coop_relay.cpp PROPERTIES COMPILE_DEFINITIONS COOP_RELAY_EMBED)
if(WIN32)
    target_link_libraries(g2c_runtime PUBLIC ole32 oleaut32)
endif()
if(MSVC)
    target_compile_options(g2c_runtime PUBLIC /utf-8 /permissive- /W3)
endif()

# ---------------------------------------------------------------- lifted code
find_package(Python3 COMPONENTS Interpreter REQUIRED)
set(G2C_RECOMP_DIR "${CMAKE_BINARY_DIR}/recomp")
if(EXISTS "${G2C_DOL}")
    set(G2C_RECOMP_OUT "${G2C_RECOMP_DIR}/recomp_decls.hpp" "${G2C_RECOMP_DIR}/recomp_register.cpp")
    set(G2C_RECOMP_SRCS "${G2C_RECOMP_DIR}/recomp_register.cpp")
    math(EXPR _last "${G2C_SHARDS} - 1")
    foreach(i RANGE 0 ${_last})
        if(i LESS 10)
            set(_n "0${i}")
        else()
            set(_n "${i}")
        endif()
        list(APPEND G2C_RECOMP_OUT "${G2C_RECOMP_DIR}/recomp_funcs_${_n}.cpp")
        list(APPEND G2C_RECOMP_SRCS "${G2C_RECOMP_DIR}/recomp_funcs_${_n}.cpp")
    endforeach()
    add_custom_command(
        OUTPUT ${G2C_RECOMP_OUT}
        COMMAND ${Python3_EXECUTABLE} "${CMAKE_CURRENT_SOURCE_DIR}/tools/dol2cpp.py"
            --dol "${G2C_DOL}" --symbols "${G2C_SYMBOLS}" --splits "${G2C_SPLITS}"
            --units "${G2C_LIFT_UNITS}" --also "${G2C_LIFT_ALSO}"
            --out "${G2C_RECOMP_DIR}" --shards ${G2C_SHARDS}
        DEPENDS "${G2C_DOL}" "${G2C_SYMBOLS}" "${G2C_SPLITS}" "${CMAKE_CURRENT_SOURCE_DIR}/tools/dol2cpp.py"
        COMMENT "Lifting main.dol (${G2C_LIFT_UNITS}) to C++"
        VERBATIM)
    if(MSVC)
        set_source_files_properties(${G2C_RECOMP_SRCS} PROPERTIES COMPILE_OPTIONS "/O1;/bigobj")
    endif()
    message(STATUS "Galaxy2Coop: lifting ${G2C_DOL} (units: ${G2C_LIFT_UNITS})")
else()
    set(G2C_RECOMP_SRCS src/recomp_stub.cpp)
    message(WARNING "Galaxy2Coop: G2C_DOL not found (${G2C_DOL}); building without lifted code")
endif()

# ---------------------------------------------------------------- executable
add_executable(Galaxy2Coop
    src/main.cpp
    src/launcher.cpp
    src/launcher_settings.cpp
    src/save_manager.cpp
    src/save_profiles.cpp
    src/save_picker.cpp
    src/button_prompts.cpp
    src/startup.cpp
    src/first_run.cpp
    src/coop_panel.cpp
    src/powerup_bar.cpp
    src/item_icons.cpp
    src/discord_presence.cpp
    src/galaxy_names.cpp
    src/join_screen.cpp
    src/coop_yoshi_patch.cpp
    src/crash_report.cpp
    src/title_menu.cpp
    src/party_clock.cpp
    src/party_result.cpp
    src/party_board.cpp
    src/gpu_canvas.cpp
    src/logo_resource.cpp
    src/disc_archive.cpp
    src/disc_image.cpp
    src/updater.cpp
    src/wii_remote.cpp
    src/input_binds.cpp
    src/layout/nw4r_layout.cpp
    src/smoke_test.cpp
    ${G2C_RECOMP_SRCS})
# The executable and its data go in bin/ next to the sources, not inside the build folder
# ($<0:> keeps Visual Studio from adding a Release subfolder). G2C_BIN_DIR moves them, so a second
# build tree can build while bin/Galaxy2Coop.exe is running.
set(G2C_BIN_DIR "${CMAKE_CURRENT_SOURCE_DIR}/bin" CACHE PATH "Folder for Galaxy2Coop.exe and its data")
set_target_properties(Galaxy2Coop PROPERTIES RUNTIME_OUTPUT_DIRECTORY "${G2C_BIN_DIR}/$<0:>")
target_include_directories(Galaxy2Coop PRIVATE src "${G2C_RECOMP_DIR}" "${CMAKE_BINARY_DIR}/generated")
target_link_libraries(Galaxy2Coop PRIVATE g2c_runtime imgui SDL3::SDL3-static g2c_zstd)
if(WIN32)
    target_link_libraries(Galaxy2Coop PRIVATE dwmapi dbghelp dxgi winhttp bcrypt)
endif()
# The release version (the GitHub tag is v<this>), and the repository the game looks in for newer ones.
set(G2C_VERSION "0.9.0" CACHE STRING "Release version; the GitHub tag is v<this>")
set(G2C_UPDATE_REPO "" CACHE STRING "GitHub owner/repo for auto-update (empty: updates off)")
if(G2C_UPDATE_REPO)
    target_compile_definitions(Galaxy2Coop PRIVATE G2C_UPDATE_REPO="${G2C_UPDATE_REPO}")
endif()
# The build's identity (build_info.hpp: G2C_BUILD_HASH, G2C_BUILD_LABEL "Early Beta (<hash>)"), its
# git commit at build time: log.txt and crash reports name the exact build
add_custom_target(g2c_build_info ALL
    COMMAND "${CMAKE_COMMAND}" "-DOUT=${CMAKE_BINARY_DIR}/generated/build_info.hpp" "-DSRC=${CMAKE_CURRENT_SOURCE_DIR}" "-DRELEASE=${G2C_RELEASE}" "-DVERSION=${G2C_VERSION}"
            -P "${CMAKE_CURRENT_SOURCE_DIR}/cmake/build_info.cmake"
    BYPRODUCTS "${CMAKE_BINARY_DIR}/generated/build_info.hpp"
    COMMENT "build identity")
add_dependencies(Galaxy2Coop g2c_build_info)
# Developer tools (the F1 panel, Debug Warp) are off in a player build; G2C_DEV=1 in the environment turns them on anyway.
option(G2C_DEV_TOOLS "Developer panel, Debug Warp" OFF)
if(G2C_DEV_TOOLS)
    target_compile_definitions(Galaxy2Coop PRIVATE G2C_DEV_TOOLS=1)
endif()
# The power-up switcher (Settings > Gameplay; buttons 1 and 2 change power-ups) is for test builds only,
# not official releases: off, it has no row and does nothing, even when a host has it on.
option(G2C_POWERUP_SWITCHER "Power-up switcher in Settings > Gameplay (solo play only; off while hosting or joined)" ON)
if(G2C_POWERUP_SWITCHER)
    target_compile_definitions(g2c_runtime PUBLIC G2C_POWERUP_SWITCHER=1)  # the game and its runtime
endif()
# A release build: the build label is "Beta (<hash>)", with no "-dirty" check.
option(G2C_RELEASE "Release build label (Beta, no -dirty)" OFF)
# The room server (tools/coop_relay) players use unless their settings.ini names another:
# "host:port", a DNS name works (e.g. rooms.example.org:27016).
# Empty: 127.0.0.1:27016, a room server on the same PC.
set(G2C_DEFAULT_RELAY_SERVER "" CACHE STRING "Default room server (host:port) for room codes and public sessions")
if(G2C_DEFAULT_RELAY_SERVER)
    target_compile_definitions(Galaxy2Coop PRIVATE G2C_DEFAULT_RELAY_SERVER="${G2C_DEFAULT_RELAY_SERVER}")
endif()
# The Discord application (Developer Portal) the game shows as on players' profiles, with its
# "logo" art asset: Cosmic Co-op's. Empty: no Discord status (G2C_DISCORD_APP_ID in the environment still works).
set(G2C_DISCORD_APP_ID "1578054287156715651" CACHE STRING "Discord application id for Rich Presence and joins")
if(G2C_DISCORD_APP_ID)
    target_compile_definitions(Galaxy2Coop PRIVATE G2C_DISCORD_APP_ID="${G2C_DISCORD_APP_ID}")
endif()
if(MSVC)
    # A map of the executable's functions, for naming the offsets in a crash report
    # (src/crash_report.cpp, tools/symbolize_crash.py).
    target_link_options(Galaxy2Coop PRIVATE "/MAP:${CMAKE_BINARY_DIR}/Galaxy2Coop.map")
endif()
if(MSVC)
    set_target_properties(g2c_runtime PROPERTIES INTERPROCEDURAL_OPTIMIZATION_RELEASE ON)
    target_link_options(Galaxy2Coop PRIVATE $<$<CONFIG:Release>:/LTCG>)
endif()
# Optional executable icon, kept out of the repository (see tools/make_icon.py).
set(G2C_ICON "${CMAKE_CURRENT_SOURCE_DIR}/local/galaxy2coop.ico")
if(WIN32 AND EXISTS "${G2C_ICON}")
    enable_language(RC)
    set(G2C_ICON_RC "${CMAKE_CURRENT_BINARY_DIR}/galaxy2coop_icon.rc")
    file(WRITE "${G2C_ICON_RC}" "1 ICON \"${G2C_ICON}\"\n")
    target_sources(Galaxy2Coop PRIVATE "${G2C_ICON_RC}")
    set_property(SOURCE "${G2C_ICON_RC}" APPEND PROPERTY OBJECT_DEPENDS "${G2C_ICON}")
endif()
if(MSVC)
    set_property(DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR} PROPERTY VS_STARTUP_PROJECT Galaxy2Coop)
endif()
# Ship the symbol map (decomp metadata) next to the executable.
add_custom_command(TARGET Galaxy2Coop POST_BUILD
    COMMAND ${CMAKE_COMMAND} -E make_directory "$<TARGET_FILE_DIR:Galaxy2Coop>/data"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/sb4e01_symbols.txt"
            "$<TARGET_FILE_DIR:Galaxy2Coop>/data/sb4e01_symbols.txt"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/coop_sync_actors.txt"
            "$<TARGET_FILE_DIR:Galaxy2Coop>/data/coop_sync_actors.txt"
    COMMAND ${CMAKE_COMMAND} -E copy_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/coop_sync_bosses.txt"
            "$<TARGET_FILE_DIR:Galaxy2Coop>/data/coop_sync_bosses.txt")
# the checkpoint flags' emblem pictures (not in the code-only copy of the repository)
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/data/flags")
    add_custom_command(TARGET Galaxy2Coop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_directory_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/flags"
                "$<TARGET_FILE_DIR:Galaxy2Coop>/data/flags")
endif()
# the power-up bar's Red Star picture (SMG2's disc has no model of it; not in the code-only copy)
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/data/icons")
    add_custom_command(TARGET Galaxy2Coop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_directory_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/icons"
                "$<TARGET_FILE_DIR:Galaxy2Coop>/data/icons")
endif()
# the join screen's sky and character pictures (not in the code-only copy either)
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/data/loading")
    add_custom_command(TARGET Galaxy2Coop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_directory_if_different "${CMAKE_CURRENT_SOURCE_DIR}/data/loading"
                "$<TARGET_FILE_DIR:Galaxy2Coop>/data/loading")
endif()
# The costume characters' models, HUD icons and voice clips (costumes/ObjectData, icons, voices) go into the
# mods folder, where the game looks for them (runtime/characters.hpp). The character pack is
# separate from the code: without a costumes folder those characters show as Mario.
if(EXISTS "${CMAKE_CURRENT_SOURCE_DIR}/costumes")
    add_custom_command(TARGET Galaxy2Coop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_directory_if_different "${CMAKE_CURRENT_SOURCE_DIR}/costumes"
                "$<TARGET_FILE_DIR:Galaxy2Coop>/mods")
endif()
# Vulkan compiles its specialised TEV shaders at run time with DXC's dxcompiler.dll (LLVM/MIT
# licensed; see runtime/gx/tev_specializer.hpp). When tools/dxc holds Microsoft's release, ship the
# library and its licences next to the executable; without it Vulkan keeps the ubershader.
set(G2C_DXC_DIR "${CMAKE_CURRENT_SOURCE_DIR}/tools/dxc")
if(WIN32 AND EXISTS "${G2C_DXC_DIR}/bin/x64/dxcompiler.dll")
    add_custom_command(TARGET Galaxy2Coop POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different "${G2C_DXC_DIR}/bin/x64/dxcompiler.dll" "$<TARGET_FILE_DIR:Galaxy2Coop>/dxcompiler.dll"
        COMMAND ${CMAKE_COMMAND} -E copy_if_different "${G2C_DXC_DIR}/LICENSE-LLVM.txt" "$<TARGET_FILE_DIR:Galaxy2Coop>/dxcompiler-LICENSE-LLVM.txt"
        COMMAND ${CMAKE_COMMAND} -E copy_if_different "${G2C_DXC_DIR}/LICENCE-MIT.txt" "$<TARGET_FILE_DIR:Galaxy2Coop>/dxcompiler-LICENSE-MIT.txt")
endif()
