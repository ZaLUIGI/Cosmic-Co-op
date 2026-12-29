package jr.brian.faceship.host

import android.app.Activity
import android.app.AlertDialog
import android.content.res.AssetManager
import android.widget.ArrayAdapter

/** One shipped component and the notice file (in assets/licenses) that holds its license text. */
data class NoticeEntry(
    /** What it is part of: app, native, rust or android. */
    val kind: String,
    val name: String,
    val version: String,
    val license: String,
    val file: String,
)

private const val NOTICES_DIR = "licenses"
private const val NOTICES_INDEX = "$NOTICES_DIR/index.tsv"
private const val INDEX_FIELDS = 5
private val KINDS = setOf("app", "native", "rust", "android")

/**
 * Reads make-notices.sh's index.tsv: kind, name, version, license, file per line. Lines it can't
 * read (an unknown kind, a missing field, a file outside the folder) are left out.
 */
fun parseNoticeIndex(text: String): List<NoticeEntry> = text.lineSequence().mapNotNull { line ->
    val fields = line.split('\t')
    if (fields.size != INDEX_FIELDS) return@mapNotNull null
    val (kind, name, version, license, file) = fields
    if (kind !in KINDS || name.isBlank() || file.isBlank() || '/' in file || file.startsWith('.')) return@mapNotNull null
    NoticeEntry(kind, name, version, license, file)
}.toList()

/** The licences of what the app is made with: a list, and the text of the one tapped. */
object Licences {
    fun show(activity: Activity, title: String) {
        val entries = parseNoticeIndex(activity.assets.text(NOTICES_INDEX))
        val lines = entries.map { "${it.name} ${it.version}".trim() + "\n" + it.license }
        AlertDialog.Builder(activity)
            .setTitle(title)
            .setAdapter(ArrayAdapter(activity, android.R.layout.simple_list_item_1, lines)) { _, i -> show(activity, title, entries[i]) }
            .setPositiveButton(android.R.string.ok, null)
            .show()
    }

    private fun show(activity: Activity, title: String, entry: NoticeEntry) {
        AlertDialog.Builder(activity)
            .setTitle(entry.name)
            .setMessage(activity.assets.text("$NOTICES_DIR/${entry.file}"))
            // Back, to the list it was tapped in.
            .setOnDismissListener { if (!activity.isFinishing && !activity.isDestroyed) show(activity, title) }
            .setPositiveButton(android.R.string.ok, null)
            .show()
    }

    private fun AssetManager.text(path: String): String = open(path).bufferedReader().use { it.readText() }
}
