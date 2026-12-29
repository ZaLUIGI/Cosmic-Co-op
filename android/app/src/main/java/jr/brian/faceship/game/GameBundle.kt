package jr.brian.faceship.game

import org.json.JSONException
import org.json.JSONObject

/**
 * `manifest.json` at the root of a game bundle (`android/make-game-bundle.sh`): the game files
 * under [extracted], the HD pack under [hd] if the player made one, and the game library at
 * [library] with its SHA-256. [contract] must match [GameLibrary.FACESHIP_LIB_CONTRACT].
 */
data class GameBundleManifest(
    val format: Int,
    val gameId: String,
    val contract: Int,
    val library: String,
    val librarySha256: String,
    val extracted: String,
    val hd: String?,
    val madeBy: String?,
) {
    companion object {
        const val FILE_NAME = "manifest.json"
        const val FORMAT = 1

        /** The manifest, or [BundleProblem.BadManifest] when a field is missing or the wrong type. */
        fun parse(text: String): GameBundleManifest = try {
            val json = JSONObject(text)
            GameBundleManifest(
                format = json.getInt("format"),
                gameId = json.getString("game_id"),
                contract = json.getInt("contract"),
                library = json.getString("library"),
                librarySha256 = json.getString("library_sha256"),
                extracted = json.getString("extracted"),
                hd = if (json.isNull("hd")) null else json.getString("hd"),
                madeBy = if (json.isNull("made_by")) null else json.optString("made_by"),
            )
        } catch (e: JSONException) {
            throw BundleImportException(BundleProblem.BadManifest, e)
        }
    }
}

/** Why a game bundle wasn't imported. Each has its own message in the launcher. */
sealed interface BundleProblem {
    /** The picked or dropped file couldn't be opened or read. */
    data object CantRead : BundleProblem

    /** Not a zip, or only part of one (still copying, or damaged). */
    data object NotAZip : BundleProblem

    /** Encrypted, split, or packed in a way FaceShip doesn't read. */
    data object Unsupported : BundleProblem

    /** A zip, but without `manifest.json`: not a game bundle. */
    data object NoManifest : BundleProblem

    data object BadManifest : BundleProblem

    /** Made by a newer bundle script than this app understands. */
    data class NewerFormat(val format: Int) : BundleProblem

    /** The library was built for another version of FaceShip. */
    data class ContractMismatch(val bundle: Int, val app: Int) : BundleProblem

    /** No `sys/main.dol` under the game files folder. */
    data object NoGameFiles : BundleProblem

    /** The HD pack folder has no `pack.toml`. */
    data object NoHdManifest : BundleProblem

    /** The library the manifest names isn't in the zip. */
    data object NoLibrary : BundleProblem

    /** A path that would land outside the app's folder (`..`, absolute, backslashes). */
    data object UnsafePath : BundleProblem

    /** Far more files or bytes than any bundle has, or a file larger than it says. */
    data object TooLarge : BundleProblem

    data class NoSpace(val neededBytes: Long, val freeBytes: Long) : BundleProblem

    /** The library's SHA-256 isn't the one in the manifest. */
    data object LibraryChecksum : BundleProblem

    data class LibraryUnusable(val reason: UnusableReason) : BundleProblem

    /** A file's bytes don't match its checksum or size. */
    data object Damaged : BundleProblem

    /** Writing the files out failed (most likely the storage filled up). */
    data object CantSave : BundleProblem
}

class BundleImportException(val problem: BundleProblem, cause: Throwable? = null) :
    Exception(problem.toString(), cause)

enum class BundlePhase {
    /** Reading the manifest and checking the library. */
    Checking,

    Unpacking,

    /** Moving the unpacked files into place; can't be canceled. */
    Finishing,

    /** Removing what a canceled or interrupted import left behind. */
    CleaningUp,
}

/** [files] of [totalFiles] and [bytes] of [totalBytes] written so far (zero while checking). */
data class BundleProgress(
    val phase: BundlePhase,
    val files: Int = 0,
    val totalFiles: Int = 0,
    val bytes: Long = 0,
    val totalBytes: Long = 0,
)

/** What a finished import put in place. */
data class BundleImported(val gameId: String, val files: Int, val bytes: Long, val hdPack: Boolean)

/** What [GameBundleImporter.recover] found from an import the app was closed during. */
enum class BundleRecovery {
    Nothing,

    /** It was unpacked and checked, so it was moved into place now. */
    Finished,

    /** It hadn't finished unpacking, so what it left was removed. */
    CleanedUp,
}
