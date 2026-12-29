@file:JvmName("AppFolder")

package jr.brian.faceship.host

import android.content.Context
import java.io.File

/**
 * The app's own folder (Android/data/io.github.zaluigi.cosmiccoopr/files, which a computer can copy into):
 * extracted/ for the game, nand/ for saves, hd/pack for the HD textures, driver/ for a Vulkan driver
 * of the player's own, sb4-recomp/ for the settings and mods, import/ for a game bundle copied in,
 * and the logs. In private storage where the device has no other.
 */
fun appFolder(context: Context): File = context.getExternalFilesDir(null) ?: context.filesDir
