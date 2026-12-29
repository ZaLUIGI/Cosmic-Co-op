package jr.brian.faceship;

import android.annotation.SuppressLint;
import android.content.Intent;
import android.os.Bundle;
import android.util.Log;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import jr.brian.faceship.game.FileOwnership;
import jr.brian.faceship.game.GameLibrary;
import jr.brian.faceship.game.GameLibraryStatus;
import jr.brian.faceship.host.AppFolder;

import org.json.JSONException;
import org.json.JSONObject;

/**
 * The game, run by SDL, in a process of its own, over the launcher that started it. Its files live in
 * the app's folder ({@link AppFolder}). The game itself (libmain.so) is the player's copy from
 * {@link GameLibrary}, or the one a local build bundles; without a usable one this finishes at once,
 * back to the launcher, which says what is missing, never to SDL's error dialog.
 */
public class GameActivity extends ImmersiveActivity {
    private static final String TAG = "FaceShip";
    private static final String GAME_FILES = "extracted";
    private static final String SAVES = "nand";
    private static final String DRIVER = "driver";
    private static final String DRIVER_META = "meta.json";
    private static final String DRIVER_LIBRARY_KEY = "libraryName";
    /** Extra game options for a development run: am start ... --es args "--vk-validation". */
    private static final String EXTRA_ARGS = "args";
    /** The launcher's own options for this run (a String array). */
    public static final String EXTRA_RUN_ARGS = "run_args";
    /** With {@link #SYSTEM_DRIVER}: the device's own Vulkan driver, even where driver/ has one. */
    public static final String EXTRA_DRIVER = "driver";
    public static final String SYSTEM_DRIVER = "system";
    private static final String ENV_FLAG = "--android-env";
    private static final String SDL_LIBRARY = "SDL3";

    private static boolean filesChecked;

    /** Null when there is no usable game library: SDL then loads alone and this finishes. */
    private File gameLibrary;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        GameLibraryStatus status = GameLibrary.status(this);
        gameLibrary = status instanceof GameLibraryStatus.Ready ? ((GameLibraryStatus.Ready) status).getFile() : null;
        if (gameLibrary == null) {
            Log.w(TAG, "no usable game library: " + status);
        } else if (!filesChecked) {
            // Once per :game process and before SDL loads the game, so the game never has a file
            // open while it is replaced (a recreated activity shares the running game).
            filesChecked = true;
            FileOwnership.repairAndLog(AppFolder.appFolder(this));
        }
        // Without the game, SDL loads alone, so it never reaches its own error dialog.
        super.onCreate(savedInstanceState);
        if (gameLibrary == null) {
            returnToLauncher();
        }
    }

    /**
     * Finishing in onCreate skips onStart and onResume, so SDL's window and thread never start. The
     * launcher is under this already, but where the system closed it meanwhile.
     */
    private void returnToLauncher() {
        finish();
        startActivity(new Intent(this, HomeActivity.class)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
    }

    /**
     * SDL's own library by name; the game by its path, since the player's copy isn't in the APK's
     * library folder. Loading from app-private storage is allowed (only exec() of it is not).
     * The path is always GameLibrary's checked file, in this app's own storage or library folder.
     */
    @SuppressLint("UnsafeDynamicallyLoadedCode")
    @Override
    public void loadLibraries() {
        System.loadLibrary(SDL_LIBRARY);
        if (gameLibrary == null) {
            return;
        }
        try {
            System.load(gameLibrary.getAbsolutePath());
        } catch (UnsatisfiedLinkError e) {
            // Passed the header check but the linker refused it (damaged, missing symbols).
            Log.w(TAG, "game library failed to load", e);
            // Until a new one is imported, so that Play says so instead of trying it again.
            GameLibrary.recordLinkFailure(this, gameLibrary);
            gameLibrary = null;
        }
    }

    /** SDL dlopens this for SDL_main; the same path as loaded above, so it is the same library. */
    @Override
    protected String getMainSharedObject() {
        return gameLibrary.getAbsolutePath();
    }

    @Override
    protected String[] getArguments() {
        File home = AppFolder.appFolder(this);
        List<String> args = new ArrayList<>(Arrays.asList(
            "--android-home", home.getAbsolutePath(),
            "--disc", new File(home, GAME_FILES).getAbsolutePath(),
            "--nand", new File(home, SAVES).getAbsolutePath(),
            // The app's language, which the game and its menu read from LANG as on other systems.
            ENV_FLAG, "LANG=" + HomeActivity.systemLanguage()));
        Intent intent = getIntent();
        if (intent == null || !SYSTEM_DRIVER.equals(intent.getStringExtra(EXTRA_DRIVER))) {
            args.addAll(driverArguments(new File(home, DRIVER)));
        }
        String[] run = intent == null ? null : intent.getStringArrayExtra(EXTRA_RUN_ARGS);
        if (run != null) {
            args.addAll(Arrays.asList(run));
        }
        String extra = intent == null ? null : intent.getStringExtra(EXTRA_ARGS);
        if (extra != null && !extra.isBlank()) {
            args.addAll(Arrays.asList(extra.trim().split("\\s+")));
        }
        return args.toArray(new String[0]);
    }

    /**
     * The game's options for the driver package in {@code source}, copied into the app's private
     * folder first (a library cannot be loaded from shared storage). None where there is none.
     */
    private List<String> driverArguments(File source) {
        List<String> none = new ArrayList<>();
        File meta = new File(source, DRIVER_META);
        if (!meta.isFile()) {
            return none;
        }
        try {
            String name = new JSONObject(new String(Files.readAllBytes(meta.toPath()), StandardCharsets.UTF_8))
                .getString(DRIVER_LIBRARY_KEY);
            // A file beside meta.json, and nothing else: the name comes from the package.
            if (name.isEmpty() || !name.equals(new File(name).getName())) {
                Log.w(TAG, "driver package not used: its library is not a file in it");
                return none;
            }
            File library = new File(source, name);
            File privateDir = new File(getFilesDir(), DRIVER);
            File privateLibrary = new File(privateDir, name);
            if (!privateDir.isDirectory() && !privateDir.mkdirs()) {
                return none;
            }
            if (privateLibrary.length() != library.length() || privateLibrary.lastModified() < library.lastModified()) {
                copy(library, privateLibrary);
            }
            File tmp = new File(getCacheDir(), DRIVER);
            if (!tmp.isDirectory() && !tmp.mkdirs()) {
                return none;
            }
            return Arrays.asList(
                ENV_FLAG, "SB4_ADRENOTOOLS_DRIVER=" + privateDir.getAbsolutePath() + "/",
                ENV_FLAG, "SB4_ADRENOTOOLS_NAME=" + name,
                ENV_FLAG, "SB4_ADRENOTOOLS_TMP=" + tmp.getAbsolutePath() + "/",
                ENV_FLAG, "SB4_NATIVE_LIB_DIR=" + getApplicationInfo().nativeLibraryDir + "/");
        } catch (IOException | JSONException e) {
            Log.w(TAG, "driver package not used", e);
            return none;
        }
    }

    private static void copy(File from, File to) throws IOException {
        try (InputStream in = new FileInputStream(from); OutputStream out = new FileOutputStream(to)) {
            in.transferTo(out);
        }
    }
}
