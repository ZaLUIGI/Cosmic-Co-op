# libadrenotools (fetched by build-adrenotools.sh) and the game's way into it: a shared library
# with one C function, which the game loads only when a custom Vulkan driver is chosen.
cmake_minimum_required(VERSION 3.14)
project(sb4_adrenotools LANGUAGES C CXX)

add_subdirectory(libadrenotools)

add_library(sb4_adrenotools SHARED shim.c)
target_link_libraries(sb4_adrenotools adrenotools)
