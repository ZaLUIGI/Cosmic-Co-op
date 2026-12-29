package jr.brian.faceship.game

import android.content.Context
import java.io.File
import java.io.FileInputStream
import java.io.IOException

/** Why a game library file is there but can't be loaded. */
enum class UnusableReason {
    /** It can't be opened or read. */
    NotReadable,

    /** It isn't an ELF file (or is too short to be one). */
    NotElf,

    /** A 32-bit library; the game is 64-bit only. */
    Not64Bit,

    /** Built for another processor than arm64. */
    WrongArchitecture,

    /** An ELF library that doesn't export `SDL_main`, so it isn't the game (checked on import). */
    NoSdlMain,

    /** Built for another app contract: it doesn't export [GameLibrary.CONTRACT_SYMBOL]. */
    Mismatch,

    /** Passed the checks but the game process couldn't load it, the last time it tried. */
    LinkFailed,
}

/** Whether the game's library (`libmain.so`, built from the player's own disc) can be loaded. */
sealed interface GameLibraryStatus {
    /** [file] looks loadable; [bundled] when it came with the APK (a local build) rather than the player. */
    data class Ready(val file: File, val bundled: Boolean) : GameLibraryStatus

    data object Missing : GameLibraryStatus

    data class Unusable(val reason: UnusableReason) : GameLibraryStatus
}

/**
 * The game's library. Shared APKs never carry it (it is made from the player's disc), so the
 * player supplies it and it lives at [file]; a local build may bundle it in the APK instead. The
 * player's copy wins. The check is cheap: the file is there and readable and its ELF header says
 * 64-bit arm64, and it exports [CONTRACT_SYMBOL] (looked up once per file, then remembered in
 * [contractMarker]). It is not parsed further, so a damaged library can still fail to load; the game
 * process then records that ([recordLinkFailure]) and the same file counts as unusable until a
 * new one is imported. [GameLibraryImporter] writes [file] and checks `SDL_main` too.
 */
object GameLibrary {
    private const val DIR = "game"
    const val FILE_NAME = "libmain.so"
    private const val LINK_FAILED = "link-failed"
    private const val CONTRACT_CHECKED = "contract-checked"

    /**
     * The app contract a library must be built for: the SDL version the APK ships, the arguments
     * and environment the app passes, and the JNI and hook libraries. Bump it together with
     * `faceship_lib_contract!` in `game/app/src/android.rs`.
     */
    const val FACESHIP_LIB_CONTRACT = 2

    /** What a library built for [FACESHIP_LIB_CONTRACT] exports; only the name is looked up. */
    const val CONTRACT_SYMBOL = "faceship_contract_v$FACESHIP_LIB_CONTRACT"

    // ELF identification and header offsets (System V gABI).
    private const val HEADER_BYTES = 20
    private const val EI_CLASS = 4
    private const val EI_DATA = 5
    private const val ELFCLASS64: Byte = 2
    private const val ELFDATA2LSB: Byte = 1
    private const val E_MACHINE = 18
    private const val EM_AARCH64 = 183
    private const val BYTE_MASK = 0xFF
    private const val BITS_PER_BYTE = 8
    private val ELF_MAGIC = byteArrayOf(0x7F, 'E'.code.toByte(), 'L'.code.toByte(), 'F'.code.toByte())

    /** Where the player's copy goes: app-private, never backed up, and loadable (unlike shared storage). */
    @JvmStatic
    fun file(context: Context): File = File(dir(context), FILE_NAME)

    fun dir(context: Context): File = File(context.noBackupFilesDir, DIR)

    /** Names the library that last failed to load, by path, size and time, so a new one clears it. */
    fun linkFailureMarker(context: Context): File = File(dir(context), LINK_FAILED)

    /** Names the library last found to export [CONTRACT_SYMBOL], so its symbol table is read once per file. */
    fun contractMarker(context: Context): File = File(dir(context), CONTRACT_CHECKED)

    /** The copy a local build carries, unpacked by the installer (useLegacyPackaging). */
    @JvmStatic
    fun bundledFile(context: Context): File = File(context.applicationInfo.nativeLibraryDir, FILE_NAME)

    /** Reads a few bytes from disk: call it off the main thread where it matters. */
    @JvmStatic
    fun status(context: Context): GameLibraryStatus =
        status(file(context), bundledFile(context), linkFailureMarker(context), contractMarker(context))

    /**
     * The [player]'s copy if there is one, else the [bundled] one, else [GameLibraryStatus.Missing].
     * A copy without [CONTRACT_SYMBOL] is [UnusableReason.Mismatch]; one [linkFailure] names is
     * [UnusableReason.LinkFailed]. [contractChecked], when given, remembers a copy that passed.
     */
    fun status(player: File, bundled: File, linkFailure: File? = null, contractChecked: File? = null): GameLibraryStatus =
        when {
            player.exists() -> check(player, bundled = false, linkFailure, contractChecked)
            bundled.exists() -> check(bundled, bundled = true, linkFailure, contractChecked)
            else -> GameLibraryStatus.Missing
        }

    private fun check(file: File, bundled: Boolean, linkFailure: File?, contractChecked: File?): GameLibraryStatus {
        val header = readHeader(file) ?: return GameLibraryStatus.Unusable(UnusableReason.NotReadable)
        val problem = headerProblem(header)
            ?: contractProblem(file, contractChecked)
            ?: UnusableReason.LinkFailed.takeIf { linkFailure != null && linkFailed(linkFailure, file) }
        return if (problem == null) GameLibraryStatus.Ready(file, bundled) else GameLibraryStatus.Unusable(problem)
    }

    /** Null if [file] exports [CONTRACT_SYMBOL]; a pass is written to [marker] so the next check skips the read. */
    private fun contractProblem(file: File, marker: File?): UnusableReason? {
        val expected = stamp(file) + "\n" + CONTRACT_SYMBOL
        if (marker != null && readOrNull(marker) == expected) return null
        val exported = try {
            ElfExports.defines(file, CONTRACT_SYMBOL)
        } catch (e: IOException) {
            return UnusableReason.NotReadable
        }
        if (!exported) return UnusableReason.Mismatch
        if (marker != null) {
            try {
                marker.parentFile?.mkdirs()
                marker.writeText(expected)
            } catch (e: IOException) {
                // Only a cache: the next check reads the symbol table again.
            }
        }
        return null
    }

    private fun readOrNull(file: File): String? = try {
        if (file.isFile) file.readText() else null
    } catch (e: IOException) {
        null
    }

    /** From the game process when [library] passed [status] but the linker refused it. */
    @JvmStatic
    fun recordLinkFailure(context: Context, library: File): Boolean =
        recordLinkFailure(linkFailureMarker(context), library)

    /** Writes [marker]; false if it couldn't be written (the next Play then tries again). */
    fun recordLinkFailure(marker: File, library: File): Boolean = try {
        marker.parentFile?.mkdirs()
        marker.writeText(stamp(library))
        true
    } catch (e: IOException) {
        false
    }

    /** True while [marker] names [library] as it is now: same path, size and modified time. */
    fun linkFailed(marker: File, library: File): Boolean = try {
        marker.isFile && marker.readText() == stamp(library)
    } catch (e: IOException) {
        false
    }

    private fun stamp(library: File): String =
        listOf(library.absolutePath, library.length(), library.lastModified()).joinToString("\n")

    /** Up to the first [HEADER_BYTES] bytes; null if [file] isn't a readable file. */
    private fun readHeader(file: File): ByteArray? {
        if (!file.isFile || !file.canRead()) return null
        return try {
            FileInputStream(file).use { it.readNBytes(HEADER_BYTES) }
        } catch (e: IOException) {
            null
        }
    }

    /** What rules out a library starting with [header]; null if it is a 64-bit little-endian arm64 ELF. */
    fun headerProblem(header: ByteArray): UnusableReason? {
        if (header.size < HEADER_BYTES) return UnusableReason.NotElf
        if (!ELF_MAGIC.indices.all { header[it] == ELF_MAGIC[it] }) return UnusableReason.NotElf
        if (header[EI_CLASS] != ELFCLASS64) return UnusableReason.Not64Bit
        if (header[EI_DATA] != ELFDATA2LSB) return UnusableReason.WrongArchitecture
        val machine = (header[E_MACHINE].toInt() and BYTE_MASK) or
            ((header[E_MACHINE + 1].toInt() and BYTE_MASK) shl BITS_PER_BYTE)
        return if (machine == EM_AARCH64) null else UnusableReason.WrongArchitecture
    }
}
