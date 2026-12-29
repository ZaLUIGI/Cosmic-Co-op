package jr.brian.faceship.host

import android.app.AlertDialog
import android.content.ClipData
import android.content.Context
import android.content.DialogInterface
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.storage.StorageManager
import android.provider.OpenableColumns
import android.util.Log
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.ProgressBar
import androidx.core.content.FileProvider
import java.io.File
import java.io.FileInputStream
import java.io.FileNotFoundException
import java.io.IOException
import java.lang.ref.WeakReference
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ExecutionException
import jr.brian.faceship.GameActivity
import jr.brian.faceship.HomeActivity
import jr.brian.faceship.game.BundleImports
import jr.brian.faceship.game.BundleSource
import jr.brian.faceship.game.GameBundleImporter
import jr.brian.faceship.game.GameLibrary
import jr.brian.faceship.game.GameLibraryImporter
import jr.brian.faceship.game.GameLibraryStatus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking

/**
 * What the launcher asks of the app: [call] by name, with texts in and a text out. The launcher's
 * side is `launcher/src/host.rs`, which says what each call means, and `android/front/src/java.rs`,
 * which makes them, always from a thread of its own and never from the main one: those that show
 * something wait for the player's answer.
 */
object LauncherHost {
    private const val TAG = "FaceShip"

    /** Of the launcher's file pickers; SDL counts its own from 1. */
    private const val PICK_REQUEST = 0x5B04
    private const val ANY_TYPE = "*/*"
    private const val BINARY_TYPE = "application/octet-stream"
    private const val TEXT_TYPE = "text/plain"
    private const val SHARED_DIR = "shared"
    private const val YES = "1"

    private val main = Handler(Looper.getMainLooper())
    private var shown = WeakReference<HomeActivity>(null)
    private lateinit var context: Context
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val game by lazy { GameProcess(context) }
    private val library by lazy { GameLibraryImporter(GameLibrary.file(context), GameLibrary.linkFailureMarker(context)) }
    private val bundles by lazy { GameBundleImporter(appFolder(context), library, ::allocatableBytes) }
    private val imports by lazy {
        BundleImports(File(appFolder(context), BundleImports.DROP_DIR), bundles, library, scope, { what, e -> Log.w(TAG, what, e) }) {
            pickDocument(localOnly = true)?.let { uri -> BundleSource { seekable(uri).channel } }
        }
    }
    private val progress = ProgressBox()

    /** The file picker that is up. */
    private var picking: CompletableFuture<Uri?>? = null

    /** From the home screen as it is made, before the launcher runs in it. */
    fun attach(activity: HomeActivity) {
        context = activity.applicationContext
        shown = WeakReference(activity)
    }

    /** `+` and the answer, or `-` and why there is none. Never throws: nothing in the launcher could catch it. */
    @JvmStatic
    fun call(what: String, args: Array<String>): String = try {
        "+" + answer(what, args.asList())
    } catch (e: Exception) {
        Log.w(TAG, "the launcher's call $what failed", e)
        "-" + (e.localizedMessage ?: e.javaClass.simpleName)
    }

    private fun answer(what: String, args: List<String>): String = when (what) {
        "ask" -> ask(args[0], args[1], args.drop(2))
        "progress" -> progress.show(args[0], args[1].toLong(), args[2].toLong(), args[3])
        "progress_ended" -> progress.end()
        "pick" -> pick(args[0])
        "save" -> save(File(args[0]), args[1])
        "share" -> share(File(args[0]))
        "recover" -> recover()
        "import" -> imports.start().said()
        "import_state" -> imports.state()
        "import_stop" -> imports.stop().said()
        "program" -> program()
        "play" -> play(args[0] == YES, args.drop(1))
        "show_game" -> onScreen { it.startActivity(it.gameIntent().addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)) }
        "playing" -> if (game.playing()) YES else ""
        "ended" -> game.ended(args[0].toLong())
        "left_playing" -> game.leftPlaying()
        "licences" -> onScreen { Licences.show(it, args[0]) }
        else -> throw IllegalArgumentException("the app does not know \"$what\"")
    }

    private fun Unit.said(): String = ""

    /** Does [work] with the home screen on the main thread, and waits for what it gives. */
    private fun <T> waitFor(work: (HomeActivity, CompletableFuture<T>) -> Unit): T {
        val answer = CompletableFuture<T>()
        main.post {
            try {
                val activity = shown.get()?.takeUnless { it.isFinishing || it.isDestroyed }
                    ?: throw IllegalStateException("the app's screen is gone")
                work(activity, answer)
            } catch (e: Exception) {
                answer.completeExceptionally(e)
            }
        }
        return try {
            answer.get()
        } catch (e: ExecutionException) {
            throw e.cause as? Exception ?: e
        }
    }

    private fun onScreen(work: (HomeActivity) -> Unit): String = waitFor { activity, done ->
        work(activity)
        done.complete("")
    }

    /** The system's message box: the number of the button pressed, or "" for Back. */
    private fun ask(title: String, text: String, buttons: List<String>): String = waitFor { activity, answer ->
        val pressed = DialogInterface.OnClickListener { _, which ->
            answer.complete(
                when (which) {
                    DialogInterface.BUTTON_POSITIVE -> "0"
                    DialogInterface.BUTTON_NEGATIVE -> "1"
                    else -> "2"
                },
            )
        }
        val box = AlertDialog.Builder(activity).setTitle(title).setMessage(text).setOnDismissListener { answer.complete("") }
        buttons.getOrNull(0)?.let { box.setPositiveButton(it, pressed) }
        buttons.getOrNull(1)?.let { box.setNegativeButton(it, pressed) }
        buttons.getOrNull(2)?.let { box.setNeutralButton(it, pressed) }
        box.show().setCanceledOnTouchOutside(false)
    }

    /** How far something is, in the system's own box, for as long as the launcher has no window. */
    private class ProgressBox {
        private var box: AlertDialog? = null
        private var bar: ProgressBar? = null

        @Volatile private var stopped = false

        fun show(text: String, done: Long, total: Long, stop: String): String {
            onScreen { activity ->
                val shown = box ?: make(activity, stop).also { box = it }
                shown.setMessage(text)
                bar?.apply {
                    isIndeterminate = total <= 0
                    if (total > 0) progress = (done * STEPS / total).toInt()
                }
            }
            return if (stopped) "stop" else ""
        }

        private fun make(activity: HomeActivity, stop: String): AlertDialog {
            val bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply { max = STEPS }
            val side = (SIDE_DP * activity.resources.displayMetrics.density).toInt()
            val room = LinearLayout(activity).apply {
                setPadding(side, side / 2, side, 0)
                addView(bar, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
            }
            this.bar = bar
            stopped = false
            val made = AlertDialog.Builder(activity).setMessage("").setView(room).setCancelable(false).setNegativeButton(stop, null).show()
            // (Not the builder's own listener, which would close the box: what is under way still has to end.)
            made.getButton(DialogInterface.BUTTON_NEGATIVE).setOnClickListener {
                stopped = true
                it.isEnabled = false
            }
            return made
        }

        fun end(): String = onScreen {
            box?.dismiss()
            box = null
            bar = null
            stopped = false
        }

        private companion object {
            const val STEPS = 1000
            const val SIDE_DP = 24
        }
    }

    /** What the player picked, from [HomeActivity]; false for an answer that was not asked for here. */
    fun onPicked(request: Int, uri: Uri?): Boolean {
        if (request != PICK_REQUEST) return false
        picking?.complete(uri)
        picking = null
        return true
    }

    private fun askFor(intent: Intent): Uri? = waitFor { activity, answer ->
        check(picking == null) { "another file is being picked" }
        @Suppress("DEPRECATION")
        activity.startActivityForResult(intent, PICK_REQUEST)
        picking = answer
    }

    private fun pickDocument(localOnly: Boolean): Uri? = askFor(
        // Any type: few file managers know what a disc image or a mod archive is.
        Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(ANY_TYPE)
            .putExtra(Intent.EXTRA_LOCAL_ONLY, localOnly),
    )

    private fun seekable(uri: Uri): FileInputStream {
        val file = context.contentResolver.openFileDescriptor(uri, "r") ?: throw FileNotFoundException(uri.toString())
        return ParcelFileDescriptor.AutoCloseInputStream(file)
    }

    private fun nameOf(uri: Uri): String {
        val name = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { row ->
                if (row.moveToFirst() && !row.isNull(0)) row.getString(0) else null
            }
        }.getOrNull()
        return safeFileName(name ?: uri.lastPathSegment.orEmpty())
    }

    /** `fd:<number>:<name>` for a disc image, which is gigabytes and is read where it is; `path:<path>` of a copy otherwise. */
    private fun pick(what: String): String {
        val disc = what == "disc"
        val uri = pickDocument(localOnly = disc) ?: return ""
        val name = nameOf(uri)
        if (disc) {
            val file = context.contentResolver.openFileDescriptor(uri, "r") ?: throw FileNotFoundException(name)
            return "fd:${file.detachFd()}:$name"
        }
        // One for each kind: a locked save waits here while its key file is picked.
        val folder = File(pickedFolder(), what)
        folder.deleteRecursively()
        folder.mkdirs()
        val copy = File(folder, name)
        try {
            val from = context.contentResolver.openInputStream(uri) ?: throw FileNotFoundException(name)
            from.use { input -> copy.outputStream().use { input.copyTo(it) } }
        } catch (e: IOException) {
            copy.delete()
            throw e
        }
        return "path:" + copy.absolutePath
    }

    private fun pickedFolder() = File(File(appFolder(context), "tmp"), "picked")

    private fun save(file: File, name: String): String {
        val to = askFor(
            Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType(BINARY_TYPE).putExtra(Intent.EXTRA_TITLE, name),
        ) ?: return ""
        // "wt": a file that is written over is not to keep the end of a longer one.
        val out = context.contentResolver.openOutputStream(to, "wt") ?: throw FileNotFoundException(name)
        out.use { output -> file.inputStream().use { it.copyTo(output) } }
        return "saved"
    }

    /** A copy goes out, from the one folder other apps may be given files of. */
    private fun share(file: File): String {
        val folder = File(context.cacheDir, SHARED_DIR)
        folder.deleteRecursively()
        folder.mkdirs()
        val copy = file.copyTo(File(folder, file.name), overwrite = true)
        val uri = FileProvider.getUriForFile(context, context.packageName + ".files", copy)
        val send = Intent(Intent.ACTION_SEND)
            .setType(TEXT_TYPE)
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        send.clipData = ClipData.newRawUri(null, uri)
        return onScreen { it.startActivity(Intent.createChooser(send, null)) }
    }

    /** At each start: an import the app was closed during is finished, or what it left is removed. */
    private fun recover(): String {
        // (So that a computer has a folder to copy a zip into once the app was started.)
        File(appFolder(context), BundleImports.DROP_DIR).mkdirs()
        pickedFolder().deleteRecursively()
        runBlocking { bundles.recover { } }.getOrThrow()
        return ""
    }

    private fun program(): String = when (val status = GameLibrary.status(context)) {
        is GameLibraryStatus.Ready -> "ready:" + status.file.absolutePath
        GameLibraryStatus.Missing -> "missing"
        is GameLibraryStatus.Unusable -> "unusable:" + status.reason.name
    }

    private fun play(systemDriver: Boolean, args: List<String>): String {
        game.makeWay()
        game.started()
        return try {
            onScreen { activity ->
                val intent = activity.gameIntent().putExtra(GameActivity.EXTRA_RUN_ARGS, args.toTypedArray())
                if (systemDriver) intent.putExtra(GameActivity.EXTRA_DRIVER, GameActivity.SYSTEM_DRIVER)
                activity.startActivity(intent)
            }
        } catch (e: Exception) {
            game.notStarted()
            throw e
        }
    }

    /** Free space plus cached data the system would clear to make room; unknown lets an import try (a full disk then fails it). */
    private fun allocatableBytes(folder: File): Long {
        val storage = context.getSystemService(StorageManager::class.java)
        return try {
            storage.getAllocatableBytes(storage.getUuidForPath(folder))
        } catch (e: IOException) {
            Log.w(TAG, "allocatable space unknown", e)
            Long.MAX_VALUE
        }
    }
}

/** In bytes, as the file system counts (its own limit is 255): most of the world's letters take two or three. */
private const val LONGEST_NAME = 200

/** [name], as a document's provider gives it, as a file's name in a folder of the app's. */
internal fun safeFileName(name: String): String {
    val last = name.substringAfterLast('/').substringAfterLast('\\')
    val clean = last.filterNot { it.isISOControl() || it in ":*?\"<>|" }.trim().trimStart('.')
    if (clean.toByteArray().size <= LONGEST_NAME) return clean.ifEmpty { "file" }
    val extension = clean.substringAfterLast('.', "").cutTo(LONGEST_NAME / 4)
    return clean.cutTo(LONGEST_NAME - extension.toByteArray().size - 1).trimEnd('.') + if (extension.isEmpty()) "" else ".$extension"
}

/** The start of this, in whole characters, that is at most [bytes] long in UTF-8. */
private fun String.cutTo(bytes: Int): String {
    var end = 0
    var size = 0
    while (end < length) {
        val point = codePointAt(end)
        size += String(Character.toChars(point)).toByteArray().size
        if (size > bytes) break
        end += Character.charCount(point)
    }
    return substring(0, end)
}
