package jr.brian.faceship.game

import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.InputStream
import java.nio.channels.FileChannel
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.util.zip.CRC32
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** A game bundle zip, opened as a seekable channel (a file, or a picked document's descriptor). */
fun interface BundleSource {
    @Throws(IOException::class)
    fun open(): FileChannel
}

/**
 * Imports a game bundle in one go: reads the manifest, checks the format, the contract and the
 * library's SHA-256, checks free space against the zip's unpacked total, then streams the game
 * files and HD pack into a staging folder beside them. Only once everything is unpacked does it
 * write a ready marker, install the library through [library] and rename the folders into place,
 * so a canceled, failed or half-done import never looks complete. An import the app was closed
 * during is finished (marker there) or removed (not there) by [recover].
 *
 * Every path is checked before anything is written (no `..`, absolute paths or backslashes) and
 * each file is capped at the size the zip states, so a crafted zip can't write elsewhere or
 * unpack to more than the free space checked up front.
 */
class GameBundleImporter(
    private val home: File,
    private val library: GameLibraryImporter,
    /** The bytes that can be written under a folder. */
    private val freeBytes: (File) -> Long,
    private val contract: Int = GameLibrary.FACESHIP_LIB_CONTRACT,
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val maxTotalBytes: Long = MAX_TOTAL_BYTES,
) {
    private val mutex = Mutex()
    private val staging: File get() = File(home, STAGING_DIR)

    /** The game files and HD pack as the game reads them; the bundle's copies replace these. */
    private val targets: List<Pair<String, File>>
        get() = listOf(STAGED_GAME_FILES to File(home, GAME_FILES_DIR), STAGED_HD_PACK to File(File(home, HD_DIR), HD_PACK_DIR))

    /** The bundle's contents in place, or a [BundleImportException]; cancellation is rethrown after cleaning up. */
    suspend fun import(source: BundleSource, onProgress: (BundleProgress) -> Unit): Result<BundleImported> =
        withContext(io) {
            mutex.withLock {
                try {
                    // An earlier import whose library is in is finished first: without the rest of
                    // it the new library would be left with the old game files.
                    if (halfIn()) withContext(NonCancellable) { commit() }
                    clearStaging()
                    val imported = unpack(source, onProgress)
                    // Said first, and then looked whether it was stopped: from here it is not to be.
                    onProgress(BundleProgress(BundlePhase.Finishing, imported.files, imported.files, imported.bytes, imported.bytes))
                    currentCoroutineContext().ensureActive()
                    withContext(NonCancellable) {
                        checkStaged()
                        commit()
                    }
                    Result.success(imported)
                } catch (e: BundleImportException) {
                    Result.failure(e)
                } catch (e: IOException) {
                    Result.failure(BundleImportException(BundleProblem.CantSave, e))
                } finally {
                    withContext(NonCancellable) {
                        if (staging.exists() && !halfIn()) {
                            onProgress(BundleProgress(BundlePhase.CleaningUp))
                            clearStaging()
                        }
                    }
                }
            }
        }

    /** At start: finishes an import that was fully unpacked when the app closed, or removes one that wasn't. */
    suspend fun recover(onProgress: (BundleProgress) -> Unit): Result<BundleRecovery> =
        withContext(io + NonCancellable) {
            mutex.withLock {
                if (!staging.exists()) return@withLock Result.success(BundleRecovery.Nothing)
                try {
                    if (File(staging, READY_MARKER).isFile && stagedFoldersWhole()) {
                        onProgress(BundleProgress(BundlePhase.Finishing))
                        commit()
                        Result.success(BundleRecovery.Finished)
                    } else {
                        onProgress(BundleProgress(BundlePhase.CleaningUp))
                        Result.success(BundleRecovery.CleanedUp)
                    }
                } catch (e: BundleImportException) {
                    Result.failure(e)
                } catch (e: IOException) {
                    Result.failure(BundleImportException(BundleProblem.CantSave, e))
                } finally {
                    if (!halfIn()) clearStaging()
                }
            }
        }

    private class Plan(
        val manifest: GameBundleManifest,
        val library: BundleZipEntry,
        val files: List<Pair<BundleZipEntry, File>>,
        val folders: List<File>,
    ) {
        val totalFiles: Int get() = files.size + 1
        val totalBytes: Long get() = library.size + files.sumOf { it.first.size }
    }

    private suspend fun unpack(source: BundleSource, onProgress: (BundleProgress) -> Unit): BundleImported {
        onProgress(BundleProgress(BundlePhase.Checking))
        val channel = try {
            source.open()
        } catch (e: IOException) {
            throw BundleImportException(BundleProblem.CantRead, e)
        }
        return channel.use {
            val zip = BundleZip(it)
            val entries = readingZip { zip.entries() }
            val plan = plan(zip, entries)
            val free = freeBytes(home)
            val needed = plan.totalBytes + SPACE_MARGIN_BYTES
            if (free < needed) throw BundleImportException(BundleProblem.NoSpace(needed, free))
            staging.mkdirs()
            val progress = Progress(plan.totalFiles, plan.totalBytes, onProgress)
            unpackLibrary(zip, plan, progress)
            plan.folders.forEach { folder -> folder.mkdirs() }
            for ((entry, target) in plan.files.sortedBy { it.first.localHeaderOffset }) {
                currentCoroutineContext().ensureActive()
                target.parentFile?.mkdirs()
                copyEntry(zip, entry, target, progress)
            }
            progress.report(force = true)
            writeReady()
            BundleImported(plan.manifest.gameId, plan.totalFiles, plan.totalBytes, plan.manifest.hd != null)
        }
    }

    private fun plan(zip: BundleZip, entries: List<BundleZipEntry>): Plan {
        if (entries.any { safeParts(it.name) == null }) throw BundleImportException(BundleProblem.UnsafePath)
        val manifestEntry = entries.firstOrNull { it.name == GameBundleManifest.FILE_NAME }
            ?: throw BundleImportException(BundleProblem.NoManifest)
        if (manifestEntry.size > MAX_MANIFEST_BYTES) throw BundleImportException(BundleProblem.BadManifest)
        val text = readingZip { zip.open(manifestEntry).use { it.readNBytes(MAX_MANIFEST_BYTES) } }
        val manifest = GameBundleManifest.parse(String(text, Charsets.UTF_8))
        if (manifest.format > GameBundleManifest.FORMAT) {
            throw BundleImportException(BundleProblem.NewerFormat(manifest.format))
        }
        if (manifest.format != GameBundleManifest.FORMAT) throw BundleImportException(BundleProblem.BadManifest)
        if (manifest.contract != contract) {
            throw BundleImportException(BundleProblem.ContractMismatch(bundle = manifest.contract, app = contract))
        }
        val gamePrefix = folderPrefix(manifest.extracted)
        val hdPrefix = manifest.hd?.let { folderPrefix(it) }
        if (hdPrefix != null && (hdPrefix.startsWith(gamePrefix) || gamePrefix.startsWith(hdPrefix))) {
            throw BundleImportException(BundleProblem.BadManifest)
        }
        if (safeParts(manifest.library) == null || manifest.library.endsWith('/')) {
            throw BundleImportException(BundleProblem.BadManifest)
        }
        val libraryEntry = entries.firstOrNull { it.name == manifest.library }
            ?: throw BundleImportException(BundleProblem.NoLibrary)
        if (libraryEntry.size > GameLibraryImporter.MAX_BYTES) throw BundleImportException(BundleProblem.TooLarge)
        if (entries.none { it.name == gamePrefix + GAME_MARKER }) throw BundleImportException(BundleProblem.NoGameFiles)
        if (hdPrefix != null && entries.none { it.name == hdPrefix + HD_MANIFEST }) {
            throw BundleImportException(BundleProblem.NoHdManifest)
        }
        val files = mutableListOf<Pair<BundleZipEntry, File>>()
        val folders = mutableListOf<File>()
        for (entry in entries) {
            if (entry === libraryEntry) continue
            val (dir, prefix) = when {
                entry.name.startsWith(gamePrefix) -> STAGED_GAME_FILES to gamePrefix
                hdPrefix != null && entry.name.startsWith(hdPrefix) -> STAGED_HD_PACK to hdPrefix
                else -> continue
            }
            val rest = entry.name.removePrefix(prefix)
            if (rest.isEmpty()) continue
            val target = inside(File(staging, dir), rest)
            if (entry.isDirectory) folders += target else files += entry to target
        }
        folders += File(staging, STAGED_GAME_FILES)
        if (hdPrefix != null) folders += File(staging, STAGED_HD_PACK)
        val plan = Plan(manifest, libraryEntry, files, folders)
        if (plan.totalBytes > maxTotalBytes) throw BundleImportException(BundleProblem.TooLarge)
        return plan
    }

    /** [path] under [root]; checked again by canonical path in case the name checks missed something. */
    private fun inside(root: File, path: String): File {
        val file = File(root, path.trimEnd('/'))
        val rootPath = root.canonicalPath + File.separator
        if (!file.canonicalPath.startsWith(rootPath)) throw BundleImportException(BundleProblem.UnsafePath)
        return file
    }

    private suspend fun unpackLibrary(zip: BundleZip, plan: Plan, progress: Progress) {
        val target = File(staging, STAGED_LIBRARY)
        val digest = MessageDigest.getInstance(SHA_256)
        copyEntry(zip, plan.library, target, progress, digest)
        val actual = digest.digest().joinToString("") { "%02x".format(it) }
        if (!actual.equals(plan.manifest.librarySha256.trim(), ignoreCase = true)) {
            throw BundleImportException(BundleProblem.LibraryChecksum)
        }
        val header = FileInputStream(target).use { it.readNBytes(ELF_HEADER_BYTES) }
        GameLibrary.headerProblem(header)?.let { throw BundleImportException(BundleProblem.LibraryUnusable(it)) }
        if (!ElfExports.defines(target, GameLibraryImporter.MAIN_SYMBOL)) {
            throw BundleImportException(BundleProblem.LibraryUnusable(UnusableReason.NoSdlMain))
        }
        if (!ElfExports.defines(target, GameLibrary.CONTRACT_SYMBOL)) {
            throw BundleImportException(BundleProblem.LibraryUnusable(UnusableReason.Mismatch))
        }
    }

    /** Streams [entry] to [target], never past its stated size, checking its CRC and feeding [digest]. */
    private suspend fun copyEntry(
        zip: BundleZip,
        entry: BundleZipEntry,
        target: File,
        progress: Progress,
        digest: MessageDigest? = null,
    ) {
        val crc = CRC32()
        var written = 0L
        readingZip { zip.open(entry) }.use { input ->
            FileOutputStream(target).use { out ->
                val buffer = ByteArray(BUFFER_BYTES)
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val read = readingZip { input.read(buffer) }
                    if (read < 0) break
                    written += read
                    if (written > entry.size) throw BundleImportException(BundleProblem.TooLarge)
                    out.write(buffer, 0, read)
                    crc.update(buffer, 0, read)
                    digest?.update(buffer, 0, read)
                    progress.bytes(read.toLong())
                }
            }
        }
        if (written != entry.size || crc.value != entry.crc) throw BundleImportException(BundleProblem.Damaged)
        progress.file()
    }

    /**
     * Everything is still where it was unpacked. Something else clearing the staging folder
     * meanwhile would leave part of it, and that part must never replace the player's game files.
     */
    private fun checkStaged() {
        val whole = File(staging, STAGED_LIBRARY).isFile && File(File(staging, STAGED_GAME_FILES), GAME_MARKER).isFile
        if (!whole) throw BundleImportException(BundleProblem.CantSave)
    }

    /**
     * What is still staged is not the rest of a folder that was being deleted: one that a cleanup
     * got part way through must never take the place of the player's game files.
     */
    private fun stagedFoldersWhole(): Boolean =
        listOf(STAGED_GAME_FILES to GAME_MARKER, STAGED_HD_PACK to HD_MANIFEST).all { (name, marker) ->
            val folder = File(staging, name)
            !folder.exists() || File(folder, marker).isFile
        }

    private fun writeReady() {
        val marker = File(staging, READY_MARKER)
        FileOutputStream(marker).use { it.fd.sync() }
    }

    /** Installs the library, then swaps each staged folder in; each step can be run again after a crash. */
    private suspend fun commit() {
        val staged = File(staging, STAGED_LIBRARY)
        if (staged.isFile) {
            val source = object : LibrarySource {
                override val sizeBytes: Long = staged.length()

                override fun open(): InputStream = FileInputStream(staged)
            }
            library.import(source) { }.onFailure { error ->
                val problem = (error as? LibraryImportException)?.problem
                throw BundleImportException(
                    if (problem is ImportProblem.Unusable) BundleProblem.LibraryUnusable(problem.reason) else BundleProblem.CantSave,
                    error,
                )
            }
            staged.delete()
        }
        for ((name, live) in targets) swap(File(staging, name), live, File(staging, OLD_PREFIX + name))
    }

    private fun swap(staged: File, live: File, old: File) {
        if (!staged.exists()) return
        if (live.exists()) {
            if (old.exists()) old.deleteRecursively()
            move(live, old)
        }
        live.parentFile?.mkdirs()
        try {
            move(staged, live)
        } catch (e: IOException) {
            if (old.exists() && !live.exists()) runCatching { move(old, live) }
            throw e
        }
    }

    private fun move(from: File, to: File) {
        Files.move(from.toPath(), to.toPath(), StandardCopyOption.ATOMIC_MOVE)
    }

    /**
     * The library is in, and a folder that belongs with it could not be moved into place: the
     * rest is kept for the next start's [recover], as the old game files with the new library
     * would be two games mixed.
     */
    private fun halfIn(): Boolean =
        File(staging, READY_MARKER).isFile &&
            !File(staging, STAGED_LIBRARY).exists() &&
            targets.any { (name, _) -> File(staging, name).exists() } &&
            stagedFoldersWhole()

    /**
     * Deletes the staging folder, once the game files a failed swap left in it are back in their
     * place. While they can't be put back (no room for a rename, a file system error) the folder
     * stays, as they are the player's only copy: the next start's [recover] tries again.
     */
    private fun clearStaging() {
        val back = targets.all { (name, live) ->
            val old = File(staging, OLD_PREFIX + name)
            if (!old.exists() || live.exists()) return@all true
            live.parentFile?.mkdirs()
            runCatching { move(old, live) }.isSuccess
        }
        if (!back) return
        // With everything in, only the old files are left, and the marker goes last: closed on the
        // way, the next start says that the import is finished. Otherwise it goes first: a folder
        // that is being deleted is not one to finish.
        val allIn = !File(staging, STAGED_LIBRARY).exists() && targets.none { (name, _) -> File(staging, name).exists() }
        if (allIn) targets.forEach { (name, _) -> File(staging, OLD_PREFIX + name).deleteRecursively() }
        File(staging, READY_MARKER).delete()
        staging.deleteRecursively()
    }

    /** A read from the zip that fails is the source's fault, not the device's. */
    private inline fun <T> readingZip(block: () -> T): T = try {
        block()
    } catch (e: IOException) {
        throw BundleImportException(BundleProblem.CantRead, e)
    }

    /** Throttled progress: every [PROGRESS_STEP_BYTES] or [PROGRESS_STEP_FILES], and on [force]. */
    private class Progress(val totalFiles: Int, val totalBytes: Long, val onProgress: (BundleProgress) -> Unit) {
        private var files = 0
        private var bytes = 0L
        private var reportedBytes = 0L
        private var reportedFiles = 0

        fun bytes(count: Long) {
            bytes += count
            if (bytes - reportedBytes >= PROGRESS_STEP_BYTES) report()
        }

        fun file() {
            files++
            if (files - reportedFiles >= PROGRESS_STEP_FILES) report()
        }

        fun report(force: Boolean = false) {
            if (!force && bytes == reportedBytes && files == reportedFiles) return
            reportedBytes = bytes
            reportedFiles = files
            onProgress(BundleProgress(BundlePhase.Unpacking, files, totalFiles, bytes, totalBytes))
        }
    }

    companion object {
        /** No disc and HD pack together come near this. */
        const val MAX_TOTAL_BYTES = 64L * 1024 * 1024 * 1024

        /** Beside extracted/ under the app's files folder, so its folders rename into place. */
        const val STAGING_DIR = ".bundle-import"
        const val GAME_FILES_DIR = "extracted"
        const val HD_DIR = "hd"
        const val HD_PACK_DIR = "pack"
        internal const val STAGED_GAME_FILES = "extracted"
        internal const val STAGED_HD_PACK = "hd-pack"
        private const val STAGED_LIBRARY = "libmain.so"
        private const val OLD_PREFIX = "old-"
        internal const val READY_MARKER = "READY"
        private const val GAME_MARKER = "sys/main.dol"
        private const val HD_MANIFEST = "pack.toml"
        private const val MAX_MANIFEST_BYTES = 64 * 1024
        private const val SPACE_MARGIN_BYTES = 64L * 1024 * 1024
        private const val SHA_256 = "SHA-256"
        private const val ELF_HEADER_BYTES = 20
        private const val BUFFER_BYTES = 256 * 1024
        private const val PROGRESS_STEP_BYTES = 4L * 1024 * 1024
        private const val PROGRESS_STEP_FILES = 50

        /** The parts of a zip path that stays inside where it is unpacked; null if it could leave it. */
        fun safeParts(path: String): List<String>? {
            if (path.isEmpty() || path.startsWith('/') || '\\' in path || '\u0000' in path) return null
            val parts = path.removeSuffix("/").split('/')
            return parts.takeIf { list -> list.none { it.isEmpty() || it == "." || it == ".." || ':' in it } }
        }

        private fun folderPrefix(path: String): String {
            if (safeParts(path) == null) throw BundleImportException(BundleProblem.BadManifest)
            return if (path.endsWith('/')) path else "$path/"
        }
    }
}
