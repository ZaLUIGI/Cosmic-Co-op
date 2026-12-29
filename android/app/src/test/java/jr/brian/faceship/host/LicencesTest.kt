package jr.brian.faceship.host

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class LicencesTest {

    @Test
    fun `reads each field and leaves out lines it can't use`() {
        val index = listOf(
            "native\tSDL\t3.4.22\tZlib\tsdl-LICENSE.txt",
            "app\tFaceShip\t\tGPL-3.0-or-later\tfaceship-GPL-3.0.txt",
            "unknown\tx\t1\tMIT\tx.txt",
            "rust\tmissing-field\t1\tMIT",
            "rust\tescape\t1\tMIT\t../secret.txt",
            "",
        ).joinToString("\n")

        assertEquals(
            listOf(
                NoticeEntry("native", "SDL", "3.4.22", "Zlib", "sdl-LICENSE.txt"),
                NoticeEntry("app", "FaceShip", "", "GPL-3.0-or-later", "faceship-GPL-3.0.txt"),
            ),
            parseNoticeIndex(index),
        )
    }

    @Test
    fun `the shipped index names every native library and a text for each line`() {
        val lines = File(LICENSES_DIR, "index.tsv").readLines().filter { it.isNotEmpty() }
        val entries = parseNoticeIndex(lines.joinToString("\n"))

        assertEquals(lines.size, entries.size)
        val names = entries.map { it.name }.toSet()
        for (name in listOf("FaceShip", "SDL", "HIDAPI (in SDL)", "yuv2rgb (in SDL)", "libadrenotools", "libarchive")) {
            assertTrue("$name is missing", name in names)
        }
        assertTrue(entries.any { it.kind == "rust" })
        assertTrue(entries.any { it.kind == "android" })
        for (entry in entries) {
            assertTrue("${entry.file} is missing", File(LICENSES_DIR, entry.file).isFile)
        }
    }

    private companion object {
        const val LICENSES_DIR = "src/main/assets/licenses"
    }
}
