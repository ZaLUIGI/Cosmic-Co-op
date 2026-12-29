package jr.brian.faceship.host

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Test

class GameProcessTest {

    @Test
    fun `a game that ended by itself or was closed is told as nothing`() {
        assertEquals("", GameProcess.told(ApplicationExitInfo.REASON_EXIT_SELF, 0))
        // GameActivity ends its own process so.
        assertEquals("", GameProcess.told(ApplicationExitInfo.REASON_SIGNALED, 9))
        assertEquals("", GameProcess.told(ApplicationExitInfo.REASON_USER_REQUESTED, 0))
        assertEquals("", GameProcess.told(ApplicationExitInfo.REASON_UNKNOWN, 0))
    }

    @Test
    fun `a failure is told with its reason and number`() {
        assertEquals("crash_native:11", GameProcess.told(ApplicationExitInfo.REASON_CRASH_NATIVE, 11))
        assertEquals("crash_native:6", GameProcess.told(ApplicationExitInfo.REASON_SIGNALED, 6))
        assertEquals("crash:", GameProcess.told(ApplicationExitInfo.REASON_CRASH, 0))
        assertEquals("anr:", GameProcess.told(ApplicationExitInfo.REASON_ANR, 0))
        assertEquals("low_memory:", GameProcess.told(ApplicationExitInfo.REASON_LOW_MEMORY, 0))
    }

    @Test
    fun `the game's own exit codes reach the launcher, Restart Game's among them`() {
        assertEquals("other:1", GameProcess.told(ApplicationExitInfo.REASON_EXIT_SELF, 1))
        assertEquals("other:64", GameProcess.told(ApplicationExitInfo.REASON_EXIT_SELF, 64))
    }
}
