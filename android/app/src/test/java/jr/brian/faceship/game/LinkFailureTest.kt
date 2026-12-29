package jr.brian.faceship.game

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** A library the game process couldn't load stays unusable until the file changes. */
class LinkFailureTest {

    @get:Rule
    val temp = TemporaryFolder()

    private val player: File get() = File(temp.root, "game/libmain.so")
    private val bundled: File get() = File(temp.root, "bundled/libmain.so")
    private val marker: File get() = File(temp.root, "game/link-failed")

    private fun File.write(bytes: ByteArray): File = apply {
        parentFile?.mkdirs()
        writeBytes(bytes)
    }

    private val elf = syntheticElf(GAME_SYMBOLS)

    @Test
    fun `a recorded link failure makes the same file unusable`() {
        player.write(elf)

        assertTrue(GameLibrary.recordLinkFailure(marker, player))

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.LinkFailed), GameLibrary.status(player, bundled, marker))
    }

    @Test
    fun `a different file is not held to the old failure`() {
        player.write(elf)
        GameLibrary.recordLinkFailure(marker, player)

        player.write(elf + ByteArray(16))

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, marker))
    }

    @Test
    fun `a newer time on the same size counts as a new file`() {
        player.write(elf)
        GameLibrary.recordLinkFailure(marker, player)

        player.setLastModified(player.lastModified() + 60_000)

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, marker))
    }

    @Test
    fun `the bundled copy's failure is recorded by its own path`() {
        bundled.write(elf)
        GameLibrary.recordLinkFailure(marker, bundled)

        assertEquals(GameLibraryStatus.Unusable(UnusableReason.LinkFailed), GameLibrary.status(player, bundled, marker))

        player.write(elf)
        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, marker))
    }

    @Test
    fun `no marker, no failure`() {
        player.write(elf)

        assertEquals(GameLibraryStatus.Ready(player, bundled = false), GameLibrary.status(player, bundled, marker))
    }
}
