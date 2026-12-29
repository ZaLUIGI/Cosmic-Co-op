package jr.brian.faceship.game

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Synthetic ELF bytes built in the test only: no real game library is ever read. */
class ElfExportsTest {

    @get:Rule
    val temp = TemporaryFolder()

    private fun file(bytes: ByteArray): File = temp.newFile().apply { writeBytes(bytes) }

    private fun defines(bytes: ByteArray): Boolean = ElfExports.defines(file(bytes), SDL_MAIN)

    @Test
    fun `finds a defined global SDL_main`() {
        assertTrue(defines(syntheticElf(listOf(TestSymbol("JNI_OnLoad"), TestSymbol(SDL_MAIN)))))
    }

    @Test
    fun `a weak definition counts`() {
        assertTrue(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN, bind = STB_WEAK)))))
    }

    @Test
    fun `an imported SDL_main is not an export`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN, defined = false)))))
    }

    @Test
    fun `a local SDL_main is not an export`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN, bind = STB_LOCAL)))))
    }

    @Test
    fun `a longer or shorter name does not match`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol("SDL_main_helper"), TestSymbol("SDL_mai")))))
    }

    @Test
    fun `no section headers means no export found`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN)), sections = false)))
    }

    @Test
    fun `a symbol table past the end of the file is rejected`() {
        val elf = syntheticElf(listOf(TestSymbol(SDL_MAIN)))
        assertFalse(defines(elf.withSection(2, type = 11, offset = elf.size - 8L, size = 4096, link = 1)))
    }

    @Test
    fun `a huge symbol table is rejected without reading it`() {
        val elf = syntheticElf(listOf(TestSymbol(SDL_MAIN)))
        assertFalse(defines(elf.withSection(2, type = 11, offset = 64, size = Long.MAX_VALUE, link = 1)))
    }

    @Test
    fun `a negative offset is rejected`() {
        val elf = syntheticElf(listOf(TestSymbol(SDL_MAIN)))
        assertFalse(defines(elf.withSection(2, type = 11, offset = -1, size = 48, link = 1)))
    }

    @Test
    fun `a link to a missing string table is rejected`() {
        val elf = syntheticElf(listOf(TestSymbol(SDL_MAIN)))
        assertFalse(defines(elf.withSection(2, type = 11, offset = 72, size = 48, link = 99)))
    }

    @Test
    fun `not an ELF file`() {
        assertFalse(defines(ByteArray(256) { 0x41 }))
    }

    @Test
    fun `a file cut short`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN))).copyOf(40)))
    }

    @Test
    fun `another architecture is rejected`() {
        assertFalse(defines(syntheticElf(listOf(TestSymbol(SDL_MAIN)), machine = 62)))
    }

    @Test
    fun `nameAt needs the terminating zero inside the table`() {
        val name = SDL_MAIN.toByteArray()
        assertFalse(ElfExports.nameAt(name, 0, name))
        assertTrue(ElfExports.nameAt(name + 0, 0, name))
        assertFalse(ElfExports.nameAt(name + 0, -1, name))
    }

    private companion object {
        const val SDL_MAIN = "SDL_main"
    }
}
