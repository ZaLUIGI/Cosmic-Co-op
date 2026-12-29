package jr.brian.faceship.game

import android.util.Log
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/**
 * Files copied into the app's folder over USB or `adb push` belong to whoever copied them (shell,
 * mode 0644): the app can read them but not write them, and storage refuses a chmod. The folders
 * they are in still let the app add, rename and delete, so each such file the game writes is
 * replaced by the app's own copy (copied beside it, flushed, renamed over it).
 *
 * Only where the game and app write: game.log, the settings files, crash reports and the saves.
 * extracted/, hd/ and the mods folder are never touched (read-only there is fine, and the game
 * writes a mod's save by copy and rename, which works on any file).
 */
object FileOwnership {

    private const val TAG = "FaceShip"
    private const val GAME_LOG = "game.log"
    private const val SETTINGS_DIR = "sb4-recomp"
    private const val SETTINGS_SUFFIX = ".toml"
    private const val CRASHES_DIR = "crashes"
    private const val SAVES_DIR = "nand"
    private const val TEMP_PREFIX = "."
    private const val TEMP_SUFFIX = ".faceship-own"
    private const val MAX_NAMED = 5

    data class Report(
        val checked: Int = 0,
        val repaired: Int = 0,
        /** Files that could not be read, or replaced. */
        val failed: List<File> = emptyList(),
        /** Folders the app cannot write into, so the files in them stay as they are. */
        val lockedFolders: List<File> = emptyList(),
    ) {
        val clean: Boolean get() = repaired == 0 && failed.isEmpty() && lockedFolders.isEmpty()
    }

    /** [repair], with what it did in the log when it did anything. Never throws. */
    @JvmStatic
    fun repairAndLog(home: File): Report {
        val report = runCatching { repair(home) }.getOrElse {
            Log.w(TAG, "file ownership check failed", it)
            return Report()
        }
        if (!report.clean) {
            Log.w(
                TAG,
                "files copied in by another user: ${report.repaired} of ${report.checked} made the app's own, " +
                    "${report.failed.size} could not be (${report.failed.take(MAX_NAMED).joinToString()}), " +
                    "${report.lockedFolders.size} folders not writable (${report.lockedFolders.take(MAX_NAMED).joinToString()})",
            )
        }
        return report
    }

    fun repair(home: File): Report {
        val acc = Accumulator()
        acc.file(File(home, GAME_LOG))
        val settings = File(home, SETTINGS_DIR)
        settings.listFiles()
            ?.filter { it.name.endsWith(SETTINGS_SUFFIX) && !isTemp(it) }
            ?.forEach { acc.file(it) }
        acc.tree(File(settings, CRASHES_DIR))
        acc.tree(File(home, SAVES_DIR))
        return Report(acc.checked, acc.repaired, acc.failed, acc.lockedFolders)
    }

    private fun isTemp(file: File): Boolean = file.name.startsWith(TEMP_PREFIX) && file.name.endsWith(TEMP_SUFFIX)

    private class Accumulator {
        var checked = 0
        var repaired = 0
        val failed = mutableListOf<File>()
        val lockedFolders = mutableListOf<File>()

        fun tree(dir: File) {
            if (!dir.isDirectory || Files.isSymbolicLink(dir.toPath())) return
            val entries = dir.listFiles() ?: run {
                failed += dir
                return
            }
            // A copy left by a run that ended partway; the original is still in its place.
            entries.filter { isTemp(it) }.forEach { it.delete() }
            for (entry in entries) {
                when {
                    isTemp(entry) || Files.isSymbolicLink(entry.toPath()) -> Unit
                    entry.isDirectory -> tree(entry)
                    entry.isFile -> file(entry)
                }
            }
        }

        fun file(file: File) {
            if (!file.isFile || Files.isSymbolicLink(file.toPath())) return
            checked++
            if (file.canWrite()) return
            if (!file.canRead()) {
                failed += file
                return
            }
            val dir = file.absoluteFile.parentFile
            if (dir == null || !dir.canWrite()) {
                if (dir != null && dir !in lockedFolders) lockedFolders += dir
                return
            }
            if (replaceWithOwnCopy(file, dir)) repaired++ else failed += file
        }

        private fun replaceWithOwnCopy(file: File, dir: File): Boolean {
            val temp = File(dir, "$TEMP_PREFIX${file.name}$TEMP_SUFFIX")
            return try {
                FileInputStream(file).use { input ->
                    FileOutputStream(temp).use { output ->
                        input.copyTo(output)
                        output.fd.sync()
                    }
                }
                temp.setLastModified(file.lastModified())
                Files.move(temp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
                file.canWrite()
            } catch (e: IOException) {
                temp.delete()
                false
            } catch (e: SecurityException) {
                temp.delete()
                false
            }
        }
    }
}
