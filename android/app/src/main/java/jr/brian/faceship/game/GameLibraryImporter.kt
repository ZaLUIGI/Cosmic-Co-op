package jr.brian.faceship.game

import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext

/** Where an imported library comes from: a picked document or the adb drop folder. */
interface LibrarySource {
    /** The size if the source knows it, for progress and an early size check. */
    val sizeBytes: Long?

    @Throws(IOException::class)
    fun open(): InputStream
}

/** Why an import didn't replace the library. */
sealed interface ImportProblem {
    /** The picked or dropped file couldn't be read. */
    data object CantRead : ImportProblem

    /** Over [GameLibraryImporter.MAX_BYTES]: no game library is that big. */
    data object TooLarge : ImportProblem

    /** Copied, but it isn't a game library this device can load. */
    data class Unusable(val reason: UnusableReason) : ImportProblem

    /** The copy couldn't be written (most likely no free space). */
    data object CantSave : ImportProblem
}

class LibraryImportException(val problem: ImportProblem, cause: Throwable? = null) :
    Exception(problem.toString(), cause)

/** [copiedBytes] of [totalBytes] (null when the source doesn't say). */
data class ImportProgress(val copiedBytes: Long, val totalBytes: Long?)

/**
 * Puts a game library at [target]: copies the source to a temporary file beside it, checks its ELF
 * header and that it exports `SDL_main` and [GameLibrary.CONTRACT_SYMBOL], then renames it over [target] in one step, so a failed or
 * canceled import leaves the old library as it was. A new library clears [linkFailure].
 */
class GameLibraryImporter(
    private val target: File,
    private val linkFailure: File,
    private val maxBytes: Long = MAX_BYTES,
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val temp: File get() = File(target.parentFile, target.name + TEMP_SUFFIX)

    /**
     * The new library, or a [LibraryImportException]; cancellation is rethrown. [onFinishing] is told
     * just before the library is put in place: a cancellation after it would come too late.
     */
    suspend fun import(
        source: LibrarySource,
        onFinishing: () -> Unit = {},
        onProgress: (ImportProgress) -> Unit,
    ): Result<File> = withContext(io) {
        try {
            if ((source.sizeBytes ?: 0) > maxBytes) throw LibraryImportException(ImportProblem.TooLarge)
            target.parentFile?.mkdirs()
            copy(source, temp, onProgress)
            check(temp)
            onFinishing()
            currentCoroutineContext().ensureActive()
            Files.move(temp.toPath(), target.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            linkFailure.delete()
            Result.success(target)
        } catch (e: LibraryImportException) {
            Result.failure(e)
        } catch (e: IOException) {
            Result.failure(LibraryImportException(ImportProblem.CantSave, e))
        } finally {
            temp.delete()
        }
    }

    /** Deletes the player's copy (a bundled one stays) and any link failure it had. */
    suspend fun remove(): Result<Unit> = withContext(io) {
        linkFailure.delete()
        if (!target.exists() || target.delete()) Result.success(Unit) else Result.failure(IOException("not deleted"))
    }

    suspend fun hasPlayerCopy(): Boolean = withContext(io) { target.exists() }

    private suspend fun copy(source: LibrarySource, to: File, onProgress: (ImportProgress) -> Unit) {
        val input = try {
            source.open()
        } catch (e: IOException) {
            throw LibraryImportException(ImportProblem.CantRead, e)
        }
        input.use { stream ->
            FileOutputStream(to).use { out ->
                val buffer = ByteArray(BUFFER_BYTES)
                var copied = 0L
                var reported = -1L
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val read = try {
                        stream.read(buffer)
                    } catch (e: IOException) {
                        throw LibraryImportException(ImportProblem.CantRead, e)
                    }
                    if (read < 0) break
                    copied += read
                    if (copied > maxBytes) throw LibraryImportException(ImportProblem.TooLarge)
                    out.write(buffer, 0, read)
                    if (reported < 0 || copied - reported >= PROGRESS_STEP_BYTES) {
                        reported = copied
                        onProgress(ImportProgress(copied, source.sizeBytes))
                    }
                }
                out.fd.sync()
                onProgress(ImportProgress(copied, source.sizeBytes))
            }
        }
    }

    private fun check(file: File) {
        val header = FileInputStream(file).use { it.readNBytes(HEADER_BYTES) }
        GameLibrary.headerProblem(header)?.let { throw LibraryImportException(ImportProblem.Unusable(it)) }
        if (!ElfExports.defines(file, MAIN_SYMBOL)) {
            throw LibraryImportException(ImportProblem.Unusable(UnusableReason.NoSdlMain))
        }
        if (!ElfExports.defines(file, GameLibrary.CONTRACT_SYMBOL)) {
            throw LibraryImportException(ImportProblem.Unusable(UnusableReason.Mismatch))
        }
    }

    companion object {
        /** A game library is about 70 MB; anything this big is the wrong file. */
        const val MAX_BYTES = 512L * 1024 * 1024
        const val MAIN_SYMBOL = "SDL_main"
        private const val TEMP_SUFFIX = ".importing"
        private const val HEADER_BYTES = 20
        private const val BUFFER_BYTES = 256 * 1024
        private const val PROGRESS_STEP_BYTES = 1024L * 1024
    }
}

