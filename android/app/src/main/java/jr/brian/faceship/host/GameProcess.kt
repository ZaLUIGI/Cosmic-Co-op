package jr.brian.faceship.host

import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.content.Context
import android.os.Process
import android.os.SystemClock
import jr.brian.faceship.GameActivity

/** The game's own process (`:game`, see [GameActivity]): whether it is there, and how it ended. */
class GameProcess(private val context: Context) {

    private val manager = context.getSystemService(ActivityManager::class.java)
    private val name = context.packageName + ":game"
    private val kept = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    @Volatile private var lastOnScreen = Long.MIN_VALUE

    /** The game is there. One that has left its activity counts for as long as it takes to end. */
    fun playing(): Boolean {
        val now = SystemClock.elapsedRealtime()
        if (hasActivity()) {
            lastOnScreen = now
            return true
        }
        return lastOnScreen != Long.MIN_VALUE && now - lastOnScreen < ENDS_WITHIN_MS && pid() != null
    }

    /** The game's process is there, whatever is on the screen. */
    fun alive(): Boolean = pid() != null

    /**
     * Before a game is started: the last one's process, if it is still there without its activity, is
     * waited for, and ended if it does not end by itself. The new activity would share it, and go
     * down with it.
     */
    fun makeWay() {
        val until = SystemClock.elapsedRealtime() + ENDS_WITHIN_MS
        while (!hasActivity()) {
            val pid = pid() ?: return
            if (SystemClock.elapsedRealtime() > until) Process.killProcess(pid)
            Thread.sleep(POLL_MS)
            if (SystemClock.elapsedRealtime() > until + ENDS_WITHIN_MS) return
        }
    }

    /** A game was started now: kept until [ended] is asked, should this process go before that. */
    fun started() {
        kept.edit().putLong(PLAYED_AT, System.currentTimeMillis()).commit()
    }

    /** It was not started after all. */
    fun notStarted() {
        kept.edit().remove(PLAYED_AT).commit()
    }

    /** When the game was started whose end was never asked for, in milliseconds; "" for none. */
    fun leftPlaying(): String = kept.getLong(PLAYED_AT, 0).takeIf { it > 0 }?.toString().orEmpty()

    /** How the game started at [since] or later ended: see [told]. The system takes a moment to know. */
    fun ended(since: Long): String {
        notStarted()
        val until = SystemClock.elapsedRealtime() + KNOWN_WITHIN_MS
        while (true) {
            val exit = manager.getHistoricalProcessExitReasons(context.packageName, 0, MAX_EXITS)
                .filter { it.processName == name && it.timestamp >= since }
                .maxByOrNull { it.timestamp }
            if (exit != null) return told(exit.reason, exit.status)
            if (SystemClock.elapsedRealtime() > until) return ""
            Thread.sleep(POLL_MS)
        }
    }

    private fun hasActivity(): Boolean = manager.appTasks.any { task ->
        // (A task that has just gone has no info.)
        runCatching { task.taskInfo.topActivity?.className }.getOrNull() == GameActivity::class.java.name
    }

    private fun pid(): Int? = manager.runningAppProcesses?.firstOrNull { it.processName == name }?.pid

    companion object {
        private const val PREFS = "launcher"
        private const val PLAYED_AT = "played_at"
        private const val ENDS_WITHIN_MS = 3000L
        private const val KNOWN_WITHIN_MS = 1500L
        private const val POLL_MS = 50L
        private const val MAX_EXITS = 8

        /** What a program that goes wrong is sent: SIGILL, SIGTRAP, SIGABRT, SIGBUS, SIGFPE, SIGSEGV, SIGSYS. */
        private val CRASH_SIGNALS = setOf(4, 5, 6, 7, 8, 11, 31)

        /**
         * "" for a game that ended as it should (the activity ends its own process, which the system
         * records as killed), else `<reason>:<status>` for the launcher to put into words.
         */
        fun told(reason: Int, status: Int): String = when (reason) {
            ApplicationExitInfo.REASON_CRASH_NATIVE -> "crash_native:" + if (status > 0) status.toString() else ""
            ApplicationExitInfo.REASON_SIGNALED -> if (status in CRASH_SIGNALS) "crash_native:$status" else ""
            ApplicationExitInfo.REASON_CRASH, ApplicationExitInfo.REASON_INITIALIZATION_FAILURE -> "crash:"
            ApplicationExitInfo.REASON_ANR -> "anr:"
            ApplicationExitInfo.REASON_LOW_MEMORY -> "low_memory:"
            ApplicationExitInfo.REASON_EXIT_SELF -> if (status == 0) "" else "other:$status"
            else -> ""
        }
    }
}
