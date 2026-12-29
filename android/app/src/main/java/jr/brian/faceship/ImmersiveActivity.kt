package jr.brian.faceship

import android.os.Handler
import android.os.Looper
import android.os.Process
import android.view.Window
import android.view.WindowInsets
import android.view.WindowInsetsController
import org.libsdl.app.SDLActivity

/**
 * What the launcher and the game have in common: SDL's activity without the system's bars, in a
 * process that ends with it. A swipe in from the edge shows the bars for a moment.
 */
abstract class ImmersiveActivity : SDLActivity() {

    protected val mainHandler: Handler = Handler(Looper.getMainLooper())

    override fun onResume() {
        super.onResume()
        window.hideSystemBars()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) window.hideSystemBars()
    }

    /**
     * SDL's window style command (sent from its onCreate, and when the program changes its window)
     * resets the bars through the old system UI flags; hiding them again after it keeps the screen
     * full whichever style is asked for.
     */
    override fun sendCommand(command: Int, data: Any?): Boolean {
        val sent = super.sendCommand(command, data)
        if (command == COMMAND_CHANGE_WINDOW_STYLE) mainHandler.post { window.hideSystemBars() }
        return sent
    }

    /**
     * What SDL and the program it runs keep for the whole process can't start twice, so the process
     * ends with the activity and the next one gets a fresh one. Posted, so that the system hears of
     * the end of the activity first.
     */
    override fun onDestroy() {
        mainHandler.removeCallbacksAndMessages(null)
        super.onDestroy()
        if (endsProcess()) mainHandler.post { Process.killProcess(Process.myPid()) }
    }

    /** Whether the process is to go with this activity, as it is destroyed. */
    protected open fun endsProcess(): Boolean = isFinishing
}

/** Only the window that has focus on its display decides the bars there. */
fun Window.hideSystemBars() {
    insetsController?.apply {
        systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        hide(WindowInsets.Type.systemBars())
    }
}
