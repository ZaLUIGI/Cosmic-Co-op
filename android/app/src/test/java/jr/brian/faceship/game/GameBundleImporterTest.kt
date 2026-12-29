package jr.brian.faceship.game

import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.util.zip.CRC32
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Bundles are synthetic zips built here, with a synthetic ELF as the library: never game files. */
class GameBundleImporterTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val home: File get() = File(temp.root, "files")
    private val libraryFile: File get() = File(temp.root, "game/libmain.so")
    private val staging: File get() = File(home, GameBundleImporter.STAGING_DIR)
    private val extracted: File get() = File(home, "extracted")
    private val hdPack: File get() = File(home, "hd/pack")
    private val library = syntheticElf(listOf(TestSymbol("SDL_main"), TestSymbol(GameLibrary.CONTRACT_SYMBOL)), padding = 64 * 1024)

    private val gameFiles = mapOf(
        "extracted/sys/main.dol" to "dol".toByteArray(),
        "extracted/sys/boot.bin" to "SB4E01".toByteArray(),
        "extracted/files/Stage/a.arc" to ByteArray(300_000) { (it % 7).toByte() },
    )
    private val hdFiles = mapOf(
        "hd/pack/pack.toml" to "name = \"test\"".toByteArray(),
        "hd/pack/textures/b.dds" to ByteArray(2048) { 1 },
    )

    private fun importer(free: Long = Long.MAX_VALUE, contract: Int = 1) = GameBundleImporter(
        home = home,
        library = GameLibraryImporter(libraryFile, File(temp.root, "game/link-failed"), io = Dispatchers.Unconfined),
        contract = contract,
        io = Dispatchers.Unconfined,
        freeBytes = { free },
    )

    private fun manifest(
        format: Int = 1,
        contract: Int = 1,
        sha: String = sha256(library),
        hd: String? = "hd/pack/",
        libraryPath: String = LIB_PATH,
    ): ByteArray = JSONObject()
        .put("format", format)
        .put("game_id", "SB4E01")
        .put("contract", contract)
        .put("library", libraryPath)
        .put("library_sha256", sha)
        .put("extracted", "extracted/")
        .put("hd", hd ?: JSONObject.NULL)
        .put("made_by", "test")
        .toString()
        .toByteArray()

    private fun zip(entries: Map<String, ByteArray>, stored: Boolean = false, name: String = "bundle.zip"): File {
        val file = File(temp.root, name)
        ZipOutputStream(FileOutputStream(file)).use { out ->
            for ((path, bytes) in entries) {
                val entry = ZipEntry(path)
                if (stored) {
                    entry.method = ZipEntry.STORED
                    entry.size = bytes.size.toLong()
                    entry.crc = CRC32().apply { update(bytes) }.value
                }
                out.putNextEntry(entry)
                out.write(bytes)
                out.closeEntry()
            }
        }
        return file
    }

    private fun bundle(
        manifest: ByteArray = manifest(),
        extra: Map<String, ByteArray> = emptyMap(),
        hd: Boolean = true,
        stored: Boolean = false,
    ): File = zip(
        linkedMapOf("manifest.json" to manifest, LIB_PATH to library) + gameFiles + (if (hd) hdFiles else emptyMap()) + extra,
        stored,
    )

    private fun source(file: File) = BundleSource { FileInputStream(file).channel }

    private fun problem(result: Result<*>): BundleProblem =
        (result.exceptionOrNull() as BundleImportException).problem

    private fun oldGame() {
        File(extracted, "sys").mkdirs()
        File(extracted, "sys/main.dol").writeText("old")
        File(extracted, "old-only.txt").writeText("old")
    }

    @Test
    fun `a bundle puts the game files, HD pack and library in place`() = runTest {
        oldGame()
        val progress = mutableListOf<BundleProgress>()

        val result = importer().import(source(bundle())) { progress += it }

        val imported = result.getOrThrow()
        assertEquals("SB4E01", imported.gameId)
        assertEquals(gameFiles.size + hdFiles.size + 1, imported.files)
        assertTrue(imported.hdPack)
        gameFiles.forEach { (path, bytes) -> assertTrue(path, File(home, path).readBytes().contentEquals(bytes)) }
        hdFiles.forEach { (path, bytes) -> assertTrue(path, File(home, path).readBytes().contentEquals(bytes)) }
        assertFalse(File(extracted, "old-only.txt").exists())
        assertTrue(libraryFile.readBytes().contentEquals(library))
        assertFalse(staging.exists())
        val last = progress.last { it.phase == BundlePhase.Unpacking }
        assertEquals(imported.files, last.files)
        assertEquals(last.totalBytes, last.bytes)
        // Put in place, and then the old game's files go.
        assertEquals(listOf(BundlePhase.Finishing, BundlePhase.CleaningUp), progress.takeLast(2).map { it.phase })
    }

    @Test
    fun `stored entries, as make-game-bundle writes them, import too`() = runTest {
        val result = importer().import(source(bundle(stored = true))) { }

        assertTrue(result.isSuccess)
        assertEquals("dol", File(extracted, "sys/main.dol").readText())
    }

    @Test
    fun `a bundle without an HD pack leaves the one there alone`() = runTest {
        File(hdPack, "pack.toml").apply { parentFile?.mkdirs() }.writeText("mine")

        val result = importer().import(source(bundle(manifest = manifest(hd = null), hd = false))) { }

        assertFalse(result.getOrThrow().hdPack)
        assertEquals("mine", File(hdPack, "pack.toml").readText())
    }

    @Test
    fun `a library for another contract is refused before anything is written`() = runTest {
        oldGame()

        val result = importer(contract = 2).import(source(bundle(manifest = manifest(contract = 1)))) { }

        assertEquals(BundleProblem.ContractMismatch(bundle = 1, app = 2), problem(result))
        assertEquals("old", File(extracted, "sys/main.dol").readText())
        assertFalse(libraryFile.exists())
        assertFalse(staging.exists())
    }

    @Test
    fun `a newer format asks for an app update`() = runTest {
        val result = importer().import(source(bundle(manifest = manifest(format = 2)))) { }

        assertEquals(BundleProblem.NewerFormat(2), problem(result))
    }

    @Test
    fun `a library whose checksum differs changes nothing`() = runTest {
        oldGame()

        val result = importer().import(source(bundle(manifest = manifest(sha = "0".repeat(64))))) { }

        assertEquals(BundleProblem.LibraryChecksum, problem(result))
        assertEquals("old", File(extracted, "sys/main.dol").readText())
        assertFalse(libraryFile.exists())
        assertFalse(staging.exists())
    }

    @Test
    fun `a path leaving the folder is refused and nothing is written`() = runTest {
        val result = importer().import(source(bundle(extra = mapOf("extracted/../../evil.txt" to "x".toByteArray())))) { }

        assertEquals(BundleProblem.UnsafePath, problem(result))
        assertFalse(File(temp.root, "evil.txt").exists())
        assertFalse(File(home, "evil.txt").exists())
        assertFalse(extracted.exists())
    }

    @Test
    fun `unsafe names are caught`() {
        listOf("/abs", "a/../b", "..", "a\\b", "C:/x", "a//b", "./a").forEach {
            assertEquals(it, null, GameBundleImporter.safeParts(it))
        }
        assertEquals(listOf("extracted", "sys"), GameBundleImporter.safeParts("extracted/sys/"))
    }

    @Test
    fun `an entry that inflates past its stated size is stopped`() = runTest {
        val bomb = ByteArray(1_000_000)
        val file = bundle(extra = mapOf("extracted/files/bomb.bin" to bomb))
        understateSize(file, "extracted/files/bomb.bin", 10)

        val result = importer().import(source(file)) { }

        assertEquals(BundleProblem.TooLarge, problem(result))
        assertFalse(staging.exists())
        assertFalse(extracted.exists())
    }

    @Test
    fun `a damaged file is caught by its checksum`() = runTest {
        val file = bundle(stored = true)
        corrupt(file, ByteArray(32) { (it % 7).toByte() })

        val result = importer().import(source(file)) { }

        assertEquals(BundleProblem.Damaged, problem(result))
        assertFalse(extracted.exists())
    }

    @Test
    fun `too little room is said up front with both sizes`() = runTest {
        val result = importer(free = 1_000).import(source(bundle())) { }

        val problem = problem(result) as BundleProblem.NoSpace
        assertEquals(1_000L, problem.freeBytes)
        assertTrue(problem.neededBytes > 300_000)
        assertFalse(staging.exists())
    }

    @Test
    fun `not a zip, no manifest, no game files and no library each say so`() = runTest {
        val notZip = File(temp.root, "x.zip").apply { writeText("hello, not a zip at all") }
        assertEquals(BundleProblem.NotAZip, problem(importer().import(source(notZip)) { }))

        val noManifest = zip(gameFiles, name = "a.zip")
        assertEquals(BundleProblem.NoManifest, problem(importer().import(source(noManifest)) { }))

        val noGame = zip(mapOf("manifest.json" to manifest(hd = null), LIB_PATH to library), name = "b.zip")
        assertEquals(BundleProblem.NoGameFiles, problem(importer().import(source(noGame)) { }))

        val noLib = zip(mapOf("manifest.json" to manifest(hd = null)) + gameFiles, name = "c.zip")
        assertEquals(BundleProblem.NoLibrary, problem(importer().import(source(noLib)) { }))

        val badJson = zip(mapOf("manifest.json" to "{".toByteArray()), name = "d.zip")
        assertEquals(BundleProblem.BadManifest, problem(importer().import(source(badJson)) { }))
    }

    @Test
    fun `a library that isn't the game is refused`() = runTest {
        val notGame = syntheticElf(listOf(TestSymbol("other")))
        val file = zip(
            linkedMapOf("manifest.json" to manifest(sha = sha256(notGame), hd = null), LIB_PATH to notGame) + gameFiles,
        )

        val result = importer().import(source(file)) { }

        assertEquals(BundleProblem.LibraryUnusable(UnusableReason.NoSdlMain), problem(result))
    }

    @Test
    fun `a library without the contract stamp is refused before unpacking`() = runTest {
        val unstamped = syntheticElf(listOf(TestSymbol("SDL_main")))
        val file = zip(
            linkedMapOf("manifest.json" to manifest(sha = sha256(unstamped), hd = null), LIB_PATH to unstamped) + gameFiles,
        )

        val result = importer().import(source(file)) { }

        assertEquals(BundleProblem.LibraryUnusable(UnusableReason.Mismatch), problem(result))
        assertFalse(extracted.exists())
    }

    @Test
    fun `canceling while unpacking removes what was unpacked and keeps the old files`() = runTest {
        oldGame()
        val many = (0 until 120).associate { "extracted/files/f$it.bin" to ByteArray(16) { _ -> it.toByte() } }
        val file = bundle(extra = many)
        val importer = importer()

        val job = async {
            importer.import(source(file)) { progress ->
                if (progress.phase == BundlePhase.Unpacking && progress.files > 0) throw CancellationException("stop")
            }
        }

        try {
            job.await()
            fail("expected a cancel")
        } catch (e: CancellationException) {
            // expected
        }
        assertFalse(staging.exists())
        assertEquals("old", File(extracted, "sys/main.dol").readText())
        assertTrue(File(extracted, "old-only.txt").exists())
        assertFalse(libraryFile.exists())
    }

    @Test
    fun `an unpacked import the app closed during is finished at start`() = runTest {
        oldGame()
        File(staging, "${GameBundleImporter.STAGED_GAME_FILES}/sys").mkdirs()
        File(staging, "${GameBundleImporter.STAGED_GAME_FILES}/sys/main.dol").writeText("new")
        File(staging, GameBundleImporter.READY_MARKER).writeText("")

        val result = importer().recover { }

        assertEquals(BundleRecovery.Finished, result.getOrThrow())
        assertEquals("new", File(extracted, "sys/main.dol").readText())
        assertFalse(staging.exists())
    }

    @Test
    fun `a half unpacked import the app closed during is removed at start`() = runTest {
        oldGame()
        File(staging, "${GameBundleImporter.STAGED_GAME_FILES}/sys").mkdirs()
        File(staging, "${GameBundleImporter.STAGED_GAME_FILES}/sys/main.dol").writeText("half")

        val result = importer().recover { }

        assertEquals(BundleRecovery.CleanedUp, result.getOrThrow())
        assertEquals("old", File(extracted, "sys/main.dol").readText())
        assertFalse(staging.exists())
        assertEquals(BundleRecovery.Nothing, importer().recover { }.getOrThrow())
    }

    @Test
    fun `a Zip64 directory is read`() {
        val count = 65_600
        val file = File(temp.root, "zip64.zip")
        ZipOutputStream(FileOutputStream(file)).use { out ->
            repeat(count) {
                out.putNextEntry(ZipEntry("e/$it"))
                out.closeEntry()
            }
        }

        val entries = FileInputStream(file).channel.use { BundleZip(it).entries() }

        assertEquals(count, entries.size)
        assertEquals("e/65599", entries.last().name)
    }

    /** Rewrites the central directory's uncompressed size of [name], as a zip bomb would. */
    private fun understateSize(file: File, name: String, size: Int) {
        val bytes = file.readBytes()
        val nameBytes = name.toByteArray()
        val signature = byteArrayOf(0x50, 0x4b, 0x01, 0x02)
        val at = (0 until bytes.size - 46).first { i ->
            (0 until 4).all { bytes[i + it] == signature[it] } &&
                (0 until nameBytes.size).all { bytes[i + 46 + it] == nameBytes[it] }
        }
        for (i in 0 until 4) bytes[at + 24 + i] = (size shr (8 * i)).toByte()
        file.writeBytes(bytes)
    }

    /** Flips the first byte of the stored [content] in [file]. */
    private fun corrupt(file: File, content: ByteArray) {
        val bytes = file.readBytes()
        val at = (0..bytes.size - content.size).first { i -> content.indices.all { bytes[i + it] == content[it] } }
        bytes[at] = (bytes[at] + 1).toByte()
        file.writeBytes(bytes)
    }

    private companion object {
        const val LIB_PATH = "lib/arm64-v8a/libmain.so"
    }
}
