package jr.brian.faceship.game

import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.channels.Channels
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/**
 * The import of a game bundle, as the launcher starts it and follows it: the newest
 * `faceship-game-*.zip` in [drops] (copied in over USB; deleted once it is in), else the one the
 * player picks. The game's program by itself (`libmain.so`, built with android/build-game.sh) is
 * taken the same way.
 *
 * [state] says how it does, in the words `launcher/src/host.rs` reads.
 */
class BundleImports(
    private val drops: File,
    private val bundles: GameBundleImporter,
    private val library: GameLibraryImporter,
    private val scope: CoroutineScope,
    /** Takes what went wrong, for the system's log. */
    private val log: (String, Throwable) -> Unit,
    /** The system's file picker, waited for; null when the player backs out. */
    private val pick: () -> BundleSource?,
) {
    private var told = IDLE
    private var ended = true
    private var job: Job? = null

    /** The dropped files that did not go in: the picker comes up instead of the same one again. */
    private val refused = mutableSetOf<Drop>()

    /** A file copied in, known by its name, size and time, so that a new copy is a new one. */
    private data class Drop(val file: File, val bytes: Long, val modified: Long)

    @Synchronized
    fun start() {
        if (job?.isActive == true) return
        say(PICKING)
        job = scope.launch { run() }
    }

    /** Ignored once the files are being put in place, or what is left over is cleared: how it ends is settled. */
    @Synchronized
    fun stop() {
        if (SETTLED.none { told.startsWith(it) }) job?.cancel()
    }

    /** How the import does; one that has ended is told of once. */
    @Synchronized
    fun state(): String = told.also { if (ended) told = IDLE }

    @Synchronized
    private fun say(state: String, last: Boolean = false) {
        told = state
        ended = last
    }

    private suspend fun run() {
        val end = try {
            val drop = findDrop()
            val source = if (drop == null) pick() else BundleSource { FileInputStream(drop.file).channel }
            currentCoroutineContext().ensureActive()
            if (source == null) IDLE else import(source, drop)
        } catch (e: CancellationException) {
            say(STOPPED, last = true)
            throw e
        } catch (e: IOException) {
            failed(BundleProblem.CantRead, e)
        } catch (e: RuntimeException) {
            // No app to pick a file with, or a provider that fails in its own way.
            failed(BundleProblem.CantRead, e)
        }
        say(end, last = true)
    }

    private suspend fun import(source: BundleSource, drop: Drop?): String {
        say(running(BundleProgress(BundlePhase.Checking)))
        val alone = isLibrary(source)
        val result = if (alone) importLibrary(source) else bundles.import(source) { say(running(it)) }.map { it.hdPack }
        val problem = result.exceptionOrNull()
        if (problem != null) {
            if (problem is CancellationException) throw problem
            if (drop != null) refused += drop
            return failed((problem as? BundleImportException)?.problem ?: BundleProblem.CantRead, problem)
        }
        drop?.file?.delete()
        return if (alone) DONE_PROGRAM else DONE + if (result.getOrDefault(false)) "1" else "0"
    }

    private fun failed(problem: BundleProblem, cause: Throwable): String {
        log("game bundle not imported", cause)
        return "failed:" + problem.told()
    }

    private suspend fun importLibrary(source: BundleSource): Result<Boolean> {
        val bytes = source.open().use { it.size() }
        val stream = object : LibrarySource {
            override val sizeBytes: Long = bytes

            override fun open(): InputStream = Channels.newInputStream(source.open())
        }
        val result = library.import(stream, onFinishing = { say(running(BundleProgress(BundlePhase.Finishing, bytes = bytes, totalBytes = bytes))) }) {
            say(running(BundleProgress(BundlePhase.Unpacking, bytes = it.copiedBytes, totalBytes = bytes)))
        }
        return result.fold({ Result.success(false) }) { error ->
            val problem = when (val why = (error as? LibraryImportException)?.problem) {
                is ImportProblem.Unusable -> BundleProblem.LibraryUnusable(why.reason)
                ImportProblem.CantRead -> BundleProblem.CantRead
                ImportProblem.TooLarge -> BundleProblem.TooLarge
                ImportProblem.CantSave, null -> BundleProblem.CantSave
            }
            Result.failure(BundleImportException(problem, error))
        }
    }

    private fun isLibrary(source: BundleSource): Boolean = source.open().use { channel ->
        val start = ByteBuffer.allocate(ELF_MAGIC.size)
        while (start.hasRemaining() && channel.read(start, start.position().toLong()) > 0) Unit
        start.array().contentEquals(ELF_MAGIC)
    }

    private fun findDrop(): Drop? {
        // So that the folder is there to copy into.
        drops.mkdirs()
        return drops.listFiles().orEmpty()
            .filter { it.isFile && (DROP_NAME.matches(it.name) || it.name == GameLibrary.FILE_NAME) }
            .map { Drop(it, it.length(), it.lastModified()) }
            .filter { it !in refused }
            .maxByOrNull { it.modified }
    }

    companion object {
        /** Under the app's folder, beside extracted/. */
        const val DROP_DIR = "import"

        /** What `sb4 android` and android/make-game-bundle.sh name the zip: faceship-game-<gameid>-c<contract>.zip. */
        val DROP_NAME = Regex("faceship-game-[A-Za-z0-9._-]+\\.zip")

        private const val IDLE = "idle"
        private const val PICKING = "picking"
        private const val STOPPED = "stopped"
        private const val DONE = "done:"
        private const val DONE_PROGRAM = "done:program"
        private val SETTLED = listOf(BundlePhase.Finishing, BundlePhase.CleaningUp).map { "running:$it" }
        private val ELF_MAGIC = byteArrayOf(0x7F, 'E'.code.toByte(), 'L'.code.toByte(), 'F'.code.toByte())

        private fun running(at: BundleProgress): String {
            val step = when (at.phase) {
                BundlePhase.Checking -> "Checking"
                BundlePhase.Unpacking -> "Unpacking"
                BundlePhase.Finishing -> "Finishing"
                BundlePhase.CleaningUp -> "CleaningUp"
            }
            return "running:$step:${at.bytes}:${at.totalBytes}"
        }
    }
}

/** The problem by its name, and its numbers, as `launcher/src/host.rs` puts it into words. */
internal fun BundleProblem.told(): String = when (this) {
    BundleProblem.CantRead -> "CantRead"
    BundleProblem.NotAZip -> "NotAZip"
    BundleProblem.Unsupported -> "Unsupported"
    BundleProblem.NoManifest -> "NoManifest"
    BundleProblem.BadManifest -> "BadManifest"
    is BundleProblem.NewerFormat -> "NewerFormat"
    is BundleProblem.ContractMismatch -> "ContractMismatch"
    BundleProblem.NoGameFiles -> "NoGameFiles"
    BundleProblem.NoHdManifest -> "NoHdManifest"
    BundleProblem.NoLibrary -> "NoLibrary"
    BundleProblem.UnsafePath -> "UnsafePath"
    BundleProblem.TooLarge -> "TooLarge"
    is BundleProblem.NoSpace -> "NoSpace:$neededBytes:$freeBytes"
    BundleProblem.LibraryChecksum -> "LibraryChecksum"
    is BundleProblem.LibraryUnusable -> "LibraryUnusable"
    BundleProblem.Damaged -> "Damaged"
    BundleProblem.CantSave -> "CantSave"
}
