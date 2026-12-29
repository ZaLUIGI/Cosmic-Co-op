package jr.brian.faceship.host

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SafeFileNameTest {

    @Test
    fun `an ordinary name stays as it is`() {
        assertEquals("My mod (v2).zip", safeFileName("My mod (v2).zip"))
        assertEquals("Étoile.7z", safeFileName("Étoile.7z"))
    }

    @Test
    fun `nothing leads out of the folder it goes into`() {
        assertEquals("passwd", safeFileName("../../etc/passwd"))
        assertEquals("evil.zip", safeFileName("..\\..\\evil.zip"))
        assertEquals("file", safeFileName(".."))
        assertEquals("file", safeFileName("a/"))
        assertEquals("file", safeFileName(""))
        assertEquals("hidden", safeFileName(".hidden"))
        assertEquals("ab.zip", safeFileName("a\u0000b\n.zip"))
    }

    @Test
    fun `a long name is cut and keeps its extension`() {
        val short = safeFileName("x".repeat(400) + ".rar")
        assertTrue(short.length <= 200)
        assertTrue(short.endsWith("x.rar"))
        assertEquals("a long name that fits is whole", "星".repeat(60) + ".zip", safeFileName("星".repeat(60) + ".zip"))
        for (letter in listOf("星", "é", "\uD83C\uDF1F")) {
            val cut = safeFileName(letter.repeat(150) + ".zip")
            assertTrue(cut, cut.toByteArray().size in 190..200)
            assertEquals("whole characters", "", cut.removeSuffix(".zip").replace(letter, ""))
        }
        assertEquals("no extension", 200, (safeFileName("y".repeat(300)) + "z").length)
    }
}
