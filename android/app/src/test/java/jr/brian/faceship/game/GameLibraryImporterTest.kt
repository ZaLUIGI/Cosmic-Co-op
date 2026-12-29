package jr.brian.faceship.game

import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Imports from fake sources holding synthetic ELF bytes: no real game library is ever read. */
class GameLibraryImporterTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val dir: File get() = File(temp.root, "game")
    private val target: File get() = File(dir, GameLibrary.FILE_NAME)
    private val marker: File get() = File(dir, "link-failed")
    private val game = syntheticElf(GAME_SYMBOLS, padding = 3 * 1024 * 1024)
    private val old = syntheticElf(GAME_SYMBOLS + TestSymbol("old"))

    private fun importer(maxBytes: Long = GameLibraryImporter.MAX_BYTES) =
        GameLibraryImporter(target, marker, maxBytes, Dispatchers.Unconfined)

    private class FakeSource(
        private val bytes: ByteArray,
        override val sizeBytes: Long? = bytes.size.toLong(),
        private val failOpen: Boolean = false,
        private val onRead: () -> Unit = {},
    ) : LibrarySource {
        var opened = false

        override fun open(): InputStream {
            if (failOpen) throw IOException("gone")
            opened = true
            return object : ByteArrayInputStream(bytes) {
                override fun read(b: ByteArray, off: Int, len: Int): Int {
                    onRead()
                    return super.read(b, off, len)
                }
            }
        }
    }

    private fun existing() {
        dir.mkdirs()
        target.writeBytes(old)
    }

    private fun Result<File>.problem(): ImportProblem? = (exceptionOrNull() as? LibraryImportException)?.problem

    private fun leftovers(): List<String> = dir.list().orEmpty().filter { it.endsWith(".importing") }

    @Test
    fun `a game library is copied into place with progress`() = runTest {
        val progress = mutableListOf<ImportProgress>()

        val result = importer().import(FakeSource(game)) { progress += it }

        assertEquals(target, result.getOrNull())
        assertArrayEquals(game, target.readBytes())
        assertEquals(ImportProgress(game.size.toLong(), game.size.toLong()), progress.last())
        assertTrue(progress.size > 1)
        assertTrue(leftovers().isEmpty())
    }

    @Test
    fun `a new import replaces the old library and clears its link failure`() = runTest {
        existing()
        GameLibrary.recordLinkFailure(marker, target)

        importer().import(FakeSource(game)) { }

        assertArrayEquals(game, target.readBytes())
        assertFalse(marker.exists())
    }

    @Test
    fun `a file that isn't an ELF leaves the old library alone`() = runTest {
        existing()

        val result = importer().import(FakeSource("not a library".toByteArray())) { }

        assertEquals(ImportProblem.Unusable(UnusableReason.NotElf), result.problem())
        assertArrayEquals(old, target.readBytes())
        assertTrue(leftovers().isEmpty())
    }

    @Test
    fun `a library without SDL_main is refused`() = runTest {
        val result = importer().import(FakeSource(syntheticElf(listOf(TestSymbol("JNI_OnLoad"))))) { }

        assertEquals(ImportProblem.Unusable(UnusableReason.NoSdlMain), result.problem())
        assertFalse(target.exists())
    }

    @Test
    fun `a library from before the contract stamp is refused and the old one kept`() = runTest {
        target.parentFile?.mkdirs()
        target.writeBytes(old)

        val result = importer().import(FakeSource(syntheticElf(listOf(TestSymbol("SDL_main"))))) { }

        assertEquals(ImportProblem.Unusable(UnusableReason.Mismatch), result.problem())
        assertArrayEquals(old, target.readBytes())
        assertTrue(leftovers().isEmpty())
    }

    @Test
    fun `a library built for another contract is refused`() = runTest {
        val other = listOf(TestSymbol("SDL_main"), TestSymbol("faceship_contract_v${GameLibrary.FACESHIP_LIB_CONTRACT + 1}"))

        val result = importer().import(FakeSource(syntheticElf(other))) { }

        assertEquals(ImportProblem.Unusable(UnusableReason.Mismatch), result.problem())
        assertFalse(target.exists())
    }

    @Test
    fun `another architecture is refused`() = runTest {
        val result = importer().import(FakeSource(syntheticElf(GAME_SYMBOLS, machine = 62))) { }

        assertEquals(ImportProblem.Unusable(UnusableReason.WrongArchitecture), result.problem())
    }

    @Test
    fun `a source that says it is too big is refused before it is read`() = runTest {
        val source = FakeSource(game, sizeBytes = 1024L * 1024 * 1024)

        val result = importer().import(source) { }

        assertEquals(ImportProblem.TooLarge, result.problem())
        assertFalse(source.opened)
    }

    @Test
    fun `a source that grows past the cap is stopped`() = runTest {
        val result = importer(maxBytes = 1024).import(FakeSource(game, sizeBytes = null)) { }

        assertEquals(ImportProblem.TooLarge, result.problem())
        assertFalse(target.exists())
        assertTrue(leftovers().isEmpty())
    }

    @Test
    fun `a source that can't be opened`() = runTest {
        val result = importer().import(FakeSource(game, failOpen = true)) { }

        assertEquals(ImportProblem.CantRead, result.problem())
    }

    @Test
    fun `cancel keeps the old library and leaves no temporary file`() = runTest(UnconfinedTestDispatcher()) {
        existing()
        var reads = 0
        var thrown: Throwable? = null
        val job = launch {
            val self = coroutineContext.job
            try {
                importer().import(FakeSource(game, onRead = { if (++reads == 2) self.cancel() })) { }
            } catch (e: CancellationException) {
                thrown = e
                throw e
            }
        }
        job.join()

        assertTrue(thrown is CancellationException)
        assertArrayEquals(old, target.readBytes())
        assertTrue(leftovers().isEmpty())
    }

    @Test
    fun `remove deletes the player's copy and its link failure`() = runTest {
        existing()
        GameLibrary.recordLinkFailure(marker, target)

        assertTrue(importer().remove().isSuccess)

        assertFalse(target.exists())
        assertFalse(marker.exists())
        assertFalse(importer().hasPlayerCopy())
    }
}
