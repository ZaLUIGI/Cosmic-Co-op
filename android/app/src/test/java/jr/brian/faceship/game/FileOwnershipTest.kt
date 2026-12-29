package jr.brian.faceship.game

import java.io.File
import java.nio.file.FileSystems
import java.nio.file.Files
import java.nio.file.attribute.BasicFileAttributes
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeFalse
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** A file made read-only stands in for one copied in over adb (owned by shell, mode 0644). */
class FileOwnershipTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val home: File get() = temp.root
    private val restore = mutableListOf<File>()

    @Before
    fun notRoot() {
        // Root writes read-only files anyway, so nothing here would be read-only.
        assumeFalse(System.getProperty("user.name") == "root")
        // Nor does Windows know whose a file is, or let a read-only one be replaced.
        assumeTrue("Unix file permissions", "posix" in FileSystems.getDefault().supportedFileAttributeViews())
    }

    @After
    fun writableAgain() {
        restore.forEach { it.setWritable(true) }
    }

    private fun write(path: String, text: String = path): File = File(home, path).apply {
        parentFile?.mkdirs()
        writeText(text)
    }

    private fun File.readOnly(): File = apply {
        check(setWritable(false))
        restore += this
    }

    private fun File.fileKey(): Any? = Files.readAttributes(toPath(), BasicFileAttributes::class.java).fileKey()

    @Test
    fun `a read-only save deep in nand is replaced by a writable copy with the same bytes and time`() {
        val save = write("nand/title/00010000/53423445/data/GameData.bin", "the player's save").readOnly()
        save.setLastModified(1_700_000_000_000)

        val report = FileOwnership.repair(home)

        assertEquals(1, report.repaired)
        assertTrue(save.canWrite())
        assertEquals("the player's save", save.readText())
        assertEquals(1_700_000_000_000, save.lastModified())
    }

    @Test
    fun `game log, settings files and crash reports are repaired`() {
        val files = listOf(
            write("game.log"),
            write("sb4-recomp/settings.toml"),
            write("sb4-recomp/bindings.toml"),
            write("sb4-recomp/crashes/crash-1.txt"),
        ).onEach { it.readOnly() }

        val report = FileOwnership.repair(home)

        assertEquals(files.size, report.repaired)
        files.forEach { assertTrue(it.path, it.canWrite()) }
    }

    @Test
    fun `game files, the HD pack and mods are never touched`() {
        val untouched = listOf(
            write("extracted/sys/boot.bin"),
            write("hd/pack/pack.toml"),
            write("sb4-recomp/mods/a mod/riivolution/a.xml"),
            write("sb4-recomp/notes.txt"),
        ).onEach { it.readOnly() }

        val report = FileOwnership.repair(home)

        assertEquals(0, report.repaired)
        untouched.forEach { assertFalse(it.path, it.canWrite()) }
    }

    @Test
    fun `writable files are left as they are`() {
        val save = write("nand/shared2/sys/SYSCONF")
        val key = save.fileKey()

        val report = FileOwnership.repair(home)

        assertTrue(report.clean)
        assertEquals(1, report.checked)
        assertEquals(key, save.fileKey())
    }

    @Test
    fun `a second run has nothing left to do`() {
        write("nand/.in-use").readOnly()
        write("nand/title/00000001/00000002/data/setting.txt").readOnly()

        assertEquals(2, FileOwnership.repair(home).repaired)
        val again = FileOwnership.repair(home)

        assertTrue(again.clean)
        assertEquals(2, again.checked)
    }

    @Test
    fun `a folder the app cannot write into is reported and its files left alone`() {
        val save = write("nand/title/data/GameData.bin").readOnly()
        val folder = save.parentFile!!.readOnly()

        val report = FileOwnership.repair(home)

        assertEquals(0, report.repaired)
        assertEquals(listOf(folder.absoluteFile), report.lockedFolders)
        assertFalse(save.canWrite())
        assertEquals("nand/title/data/GameData.bin", save.readText())
    }

    @Test
    fun `an unreadable file is reported, not copied`() {
        val save = write("nand/shared2/sys/SYSCONF").readOnly()
        check(save.setReadable(false))

        val report = FileOwnership.repair(home)

        save.setReadable(true)
        assertEquals(0, report.repaired)
        assertEquals(listOf(save), report.failed)
    }

    @Test
    fun `a copy left by a run that ended partway is removed`() {
        val left = write("nand/shared2/sys/.SYSCONF.faceship-own", "half")
        write("nand/shared2/sys/SYSCONF")

        val report = FileOwnership.repair(home)

        assertFalse(left.exists())
        assertEquals(1, report.checked)
    }

    @Test
    fun `a home with nothing in it is fine`() {
        assertTrue(FileOwnership.repair(File(home, "missing")).clean)
    }
}
