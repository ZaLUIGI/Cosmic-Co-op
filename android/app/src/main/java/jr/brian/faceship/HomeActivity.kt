package jr.brian.faceship

import android.content.Intent
import android.os.Bundle
import java.util.Locale
import jr.brian.faceship.game.FileOwnership
import jr.brian.faceship.host.GameProcess
import jr.brian.faceship.host.LauncherHost
import jr.brian.faceship.host.appFolder

/**
 * The home screen: the launcher of the other systems (`launcher/`), which SDL runs here as it runs
 * the game in [GameActivity]. `libfaceship_front.so` (`android/front`) holds it, and it draws itself
 * from the player's own game files. What only Android can do for it (picking a file, starting the
 * game, unpacking a game bundle) it asks of [LauncherHost]. Lives in the main process and never
 * loads the game.
 */
class HomeActivity : ImmersiveActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        // Started anew over a running game that outlived the launcher's process: the game is what
        // the player wants back, and a launcher above it would take it for gone.
        if (!isTaskRoot && GameProcess(this).alive()) {
            finish()
            super.onCreate(savedInstanceState)
            return
        }
        LauncherHost.attach(this)
        // Before the launcher runs, so that it never has one of the files open as it is replaced.
        FileOwnership.repairAndLog(appFolder(this))
        super.onCreate(savedInstanceState)
        if (BuildConfig.DEV_EXTRAS && savedInstanceState == null && intent.getBooleanExtra(EXTRA_AUTOSTART, false)) {
            startActivity(gameIntent())
        }
    }

    override fun getLibraries(): Array<String> = arrayOf("SDL3", "faceship_front")

    override fun getArguments(): Array<String> = arrayOf(
        "--android-home", appFolder(this).absolutePath,
        "--android-env", "LANG=" + systemLanguage(),
    )

    /** The game's activity, with adb's extras where this build passes them on. */
    fun gameIntent(): Intent {
        val game = Intent(this, GameActivity::class.java)
        if (BuildConfig.DEV_EXTRAS) {
            DEV_STRING_EXTRAS.forEach { key -> intent.getStringExtra(key)?.let { game.putExtra(key, it) } }
        }
        return game
    }

    @Deprecated("SDL's activity is a plain one")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (LauncherHost.onPicked(requestCode, data?.data.takeIf { resultCode == RESULT_OK })) return
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
    }

    /**
     * Destroyed by the system, it is made again in a process of its own: the launcher goes on from
     * what it wrote as it left the screen.
     */
    override fun endsProcess(): Boolean = true

    companion object {
        /** adb: am start -n io.github.zaluigi.cosmiccoopr/jr.brian.faceship.HomeActivity --ez autostart true */
        private const val EXTRA_AUTOSTART = "autostart"

        /** Read by GameActivity: extra game options and the driver choice. */
        private val DEV_STRING_EXTRAS = listOf("args", "driver")

        /** The language in use as LANG has it: fr_FR.UTF-8. */
        @JvmStatic
        fun systemLanguage(): String {
            val locale = Locale.getDefault()
            val country = if (locale.country.isEmpty()) "" else "_" + locale.country
            return locale.language + country + ".UTF-8"
        }
    }
}
