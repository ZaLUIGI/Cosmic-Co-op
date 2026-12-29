package jr.brian.faceship.game

import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** The import as the launcher drives it: started, asked how it does until it has ended. */
class BundleImportsTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val home: File get() = File(temp.root, "files")
    private val drops: File get() = File(home, BundleImports.DROP_DIR)
    private val libraryFile: File get() = File(temp.root, "game/libmain.so")
    private val library = syntheticElf(GAME_SYMBOLS)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val logged = mutableListOf<String>()
    private var picks = 0

    @After
    fun stop() = scope.cancel()

    private fun imports(pick: () -> BundleSource? = { null }): BundleImports {
        val toLibrary = GameLibraryImporter(libraryFile, File(temp.root, "game/link-failed"))
        val bundles = GameBundleImporter(home, toLibrary, { Long.MAX_VALUE })
        return BundleImports(drops, bundles, toLibrary, scope, { what, _ -> logged += what }) {
            picks++
            pick()
        }
    }

    private fun bundle(at: File, hd: Boolean = false, sha: String = sha256(library)): File {
        at.parentFile?.mkdirs()
        val manifest = JSONObject()
            .put("format", 1).put("game_id", "SB4E01").put("contract", GameLibrary.FACESHIP_LIB_CONTRACT)
            .put("library", "lib/arm64-v8a/libmain.so").put("library_sha256", sha)
            .put("extracted", "extracted/").put("hd", if (hd) "hd/pack/" else JSONObject.NULL).put("made_by", "test")
        val entries = linkedMapOf(
            "manifest.json" to manifest.toString().toByteArray(),
            "lib/arm64-v8a/libmain.so" to library,
            "extracted/sys/main.dol" to "dol".toByteArray(),
            "extracted/sys/boot.bin" to "SB4E01".toByteArray(),
        )
        if (hd) entries["hd/pack/pack.toml"] = "name = \"test\"".toByteArray()
        ZipOutputStream(at.outputStream()).use { out ->
            for ((path, bytes) in entries) {
                out.putNextEntry(ZipEntry(path))
                out.write(bytes)
                out.closeEntry()
            }
        }
        return at
    }

    private fun source(file: File) = BundleSource { FileInputStream(file).channel }

    /** What it ends as; everything said on the way is one of the words the launcher knows. */
    private fun endOf(imports: BundleImports): String {
        val until = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
        while (System.nanoTime() < until) {
            val state = imports.state()
            if (state != "picking" && !state.startsWith("running:")) return state
            if (state.startsWith("running:")) assertTrue(state, Regex("running:(Checking|Unpacking|Finishing|CleaningUp):\\d+:\\d+").matches(state))
            Thread.sleep(2)
        }
        throw AssertionError("the import did not end")
    }

    @Test
    fun `a bundle copied in goes first, and is gone once it is in`() {
        val drop = bundle(File(drops, "faceship-game-SB4E01-c2.zip"), hd = true)
        val imports = imports()

        imports.start()

        assertEquals("done:1", endOf(imports))
        assertEquals("told of once", "idle", imports.state())
        assertFalse(drop.exists())
        assertEquals(0, picks)
        assertArrayEquals(library, libraryFile.readBytes())
        assertTrue(File(home, "extracted/sys/main.dol").isFile)
    }

    @Test
    fun `the newest copy is taken, and other files are left alone`() {
        val old = bundle(File(drops, "faceship-game-old.zip"), sha = "0".repeat(64)).apply { setLastModified(1_000_000) }
        val other = File(drops, "holiday.zip").apply { writeText("not ours") }
        bundle(File(drops, "faceship-game-new.zip")).setLastModified(2_000_000)
        val imports = imports()

        imports.start()

        assertEquals("done:0", endOf(imports))
        assertTrue(old.exists() && other.exists())
    }

    @Test
    fun `one that did not go in is kept, and the picker comes up next time`() {
        val drop = bundle(File(drops, "faceship-game-bad.zip"), sha = "0".repeat(64))
        val good = bundle(File(temp.root, "picked.zip"))
        val imports = imports { source(good) }

        imports.start()
        assertEquals("failed:LibraryChecksum", endOf(imports))
        assertTrue(drop.exists())
        assertEquals(0, picks)
        assertEquals(listOf("game bundle not imported"), logged)

        imports.start()
        assertEquals("done:0", endOf(imports))
        assertEquals(1, picks)
    }

    @Test
    fun `a stop that comes as the files are put in place is too late, and says nothing else`() {
        for (alone in listOf(false, true)) {
            val file = if (alone) File(temp.root, "libmain.so").apply { writeBytes(library) } else bundle(File(temp.root, "late.zip"))
            val imports = imports { source(file) }
            imports.start()
            val until = System.nanoTime() + TimeUnit.SECONDS.toNanos(20)
            var state = imports.state()
            while ((state == "picking" || state.startsWith("running:")) && System.nanoTime() < until) {
                if (state.startsWith("running:Finishing")) imports.stop()
                state = imports.state()
            }
            assertEquals(if (alone) "done:program" else "done:0", state)
            assertArrayEquals(library, libraryFile.readBytes())
        }
    }

    @Test
    fun `backing out of the picker is no failure`() {
        val imports = imports()
        imports.start()
        assertEquals("idle", endOf(imports))
        assertEquals(1, picks)
        assertTrue("the folder is there to copy into", drops.isDirectory)
    }

    @Test
    fun `the game's program by itself is taken too`() {
        val file = File(temp.root, "libmain.so").apply { writeBytes(library) }
        val imports = imports { source(file) }
        imports.start()
        assertEquals("done:program", endOf(imports))
        assertArrayEquals(library, libraryFile.readBytes())

        // One for something else says why, in the bundle's own words.
        file.writeBytes(syntheticElf(listOf(TestSymbol("main"))))
        imports.start()
        assertEquals("failed:LibraryUnusable", endOf(imports))
        assertArrayEquals("the one there stays", library, libraryFile.readBytes())
    }

    @Test
    fun `a file that is no bundle, or cannot be read, says so`() {
        val text = File(temp.root, "notes.txt").apply { writeText("hello") }
        val imports = imports { source(text) }
        imports.start()
        assertEquals("failed:NotAZip", endOf(imports))

        val broken = imports { throw IOException("the provider went away") }
        broken.start()
        assertEquals("failed:CantRead", endOf(broken))
    }

    @Test
    fun `stopped, it ends as stopped and changes nothing`() {
        val picking = CountDownLatch(1)
        val go = CountDownLatch(1)
        val file = bundle(File(temp.root, "picked.zip"))
        val imports = imports {
            picking.countDown()
            go.await()
            source(file)
        }
        imports.start()
        assertTrue(picking.await(20, TimeUnit.SECONDS))
        assertEquals("picking", imports.state())
        imports.stop()
        go.countDown()
        assertEquals("stopped", endOf(imports))
        assertFalse(libraryFile.exists())
        assertFalse(File(home, "extracted").exists())
    }
}
