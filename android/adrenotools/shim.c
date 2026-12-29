// The game's entry into libadrenotools: opens a custom Vulkan driver (Mesa's Turnip) in place of
// the system's, returning its dlopen handle, or NULL.
#include <dlfcn.h>
#include <adrenotools/driver.h>

__attribute__((visibility("default")))
void *sb4_adrenotools_open(const char *tmp_dir, const char *hook_dir, const char *driver_dir, const char *driver_name) {
    return adrenotools_open_libvulkan(RTLD_NOW, ADRENOTOOLS_DRIVER_CUSTOM, tmp_dir, hook_dir, driver_dir, driver_name, NULL, NULL);
}
