package jr.brian.faceship.game

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** Synthetic ELF bytes only: no real game library is ever read. */
class GameLibraryTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val player: File get() = File(temp.root, "player/libmain.so")
    private val bundled: File get() = File(temp.root, "bundled/libmain.so")

    private fun header(
        elfClass: Int = ELFCLASS64,
        data: Int = ELFDATA2LSB,
        machine: Int = EM_AARCH64,
        size: Int = 64,
    ): ByteArray = ByteArray(size).also {
        it[0] = 0x7F
        it[1] = 'E'.code.toByte()
        it[2] = 'L'.code.toByte()
        it[3] = 'F'.code.toByte()
        it[4] = elfClass.toByte()
        it[5] = data.toByte()
        it[6] = 1
        it[16] = ET_DYN.toByte()
        it[18] = (machine and 0xFF).toByte()
        it[19] = (machine shr 8).toByte()
    }

    private val contractChecked: File get() = File(temp.root, "player/contract-checked")
    private val game = syntheticElf(GAME_SYMBOLS)
    private val unstamped = syntheticElf(listOf(TestSymbol("SDL_main")))

    private fun File.write(bytes: ByteArray): File = apply {
        parentFile?.mkdirs()
        writeBytes(bytes)
    }

    @Test
    fun `a player copy without the contract stamp is a mismatch`() {
        player.write(unstamped)

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.Mismatch), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a bundled copy without the contract stamp is a mismatch`() {
        bundled.write(unstamped)

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.Mismatch), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a copy stamped for another contract is a mismatch`() {
        val other = TestSymbol("faceship_contract_v${GameLibrary.FACESHIP_LIB_CONTRACT + 1}")
        player.write(syntheticElf(listOf(TestSymbol("SDL_main"), other)))

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.Mismatch), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a header with nothing after it is a mismatch`() {
        player.write(header())

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.Mismatch), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a pass is remembered for the same file`() {
        player.write(game)

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, contractChecked = contractChecked))
        assertTrue(contractChecked.isFile)
        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, contractChecked = contractChecked))
    }

    @Test
    fun `a remembered pass doesn't vouch for a replaced file`() {
        player.write(game)
        GameLibrary.status(player, bundled, contractChecked = contractChecked)

        player.write(unstamped)
        player.setLastModified(player.lastModified() + 60_000)

        assertEquals(
            GameLibraryStatus.Unusable(UnusableReason.Mismatch),
            GameLibrary.status(player, bundled, contractChecked = contractChecked),
        )
    }

    @Test
    fun `a mismatch is not remembered`() {
        player.write(unstamped)

        GameLibrary.status(player, bundled, contractChecked = contractChecked)

        assertFalse(contractChecked.exists())
    }

    @Test
    fun `missing when neither copy is there`() {
        assertEquals(GameLibraryStatus.Missing, GameLibrary.status(player, bundled))
    }

    @Test
    fun `the player's copy is ready`() {
        player.write(game)

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled))
    }

    @Test
    fun `falls back to the copy a local build bundles`() {
        bundled.write(game)

        assertEquals(GameLibraryStatus.Ready(bundled, bundled = true), GameLibrary.status(player, bundled))
    }

    @Test
    fun `the player's copy wins over the bundled one`() {
        player.write(game)
        bundled.write(game)

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a broken player copy is reported, not hidden by the bundled one`() {
        player.write("not a library".toByteArray())
        bundled.write(game)

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.NotElf), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a folder in its place can't be read`() {
        player.mkdirs()

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.NotReadable), GameLibrary.status(player, bundled))
    }

    @Test
    fun `an empty file is not an ELF`() {
        player.write(ByteArray(0))

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.NotElf), GameLibrary.status(player, bundled))
    }

    @Test
    fun `a 64-bit little-endian arm64 header passes`() {
        assertNull(GameLibrary.headerProblem(header()))
        assertNull(GameLibrary.headerProblem(header(size = 20)))
    }

    @Test
    fun `a header cut short is not an ELF`() {
        assertEquals(UnusableReason.NotElf, GameLibrary.headerProblem(header().copyOf(19)))
    }

    @Test
    fun `wrong magic is not an ELF`() {
        val bytes = header().also { it[1] = 'X'.code.toByte() }

        assertEquals(UnusableReason.NotElf, GameLibrary.headerProblem(bytes))
    }

    @Test
    fun `a 32-bit library is refused`() {
        assertEquals(UnusableReason.Not64Bit, GameLibrary.headerProblem(header(elfClass = ELFCLASS32, machine = EM_ARM)))
    }

    @Test
    fun `another processor is refused`() {
        assertEquals(UnusableReason.WrongArchitecture, GameLibrary.headerProblem(header(machine = EM_X86_64)))
    }

    @Test
    fun `a big-endian header is refused`() {
        assertEquals(UnusableReason.WrongArchitecture, GameLibrary.headerProblem(header(data = ELFDATA2MSB)))
    }

    private companion object {
        const val ELFCLASS32 = 1
        const val ELFCLASS64 = 2
        const val ELFDATA2LSB = 1
        const val ELFDATA2MSB = 2
        const val ET_DYN = 3
        const val EM_ARM = 40
        const val EM_X86_64 = 62
        const val EM_AARCH64 = 183
    }
}
