package app.gecko.shell

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException

/**
 * Serves album covers to Android Auto, the lockscreen and the notification,
 * and home-screen widget pictures to the launcher, which can't read the
 * app's private files. Read-only, and only plain file
 * names inside the covers folder.
 */
class ArtworkProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    private fun file(uri: Uri): File {
        val name = uri.lastPathSegment ?: throw FileNotFoundException()
        if (!SAFE_NAME.matches(name)) throw FileNotFoundException(name)
        // content://app.gecko.artwork/w/<name>: a home-screen widget's picture.
        val widget = uri.pathSegments.size == 2 && uri.pathSegments[0] == "w"
        val dir = File(context!!.filesDir, if (widget) "widgets/frames" else "core/artwork")
        val f = File(dir, name)
        if (f.parentFile?.canonicalPath != dir.canonicalPath || !f.isFile) throw FileNotFoundException(name)
        return f
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read-only")
        return ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun getType(uri: Uri): String = when (uri.lastPathSegment?.substringAfterLast('.')?.lowercase()) {
        "png" -> "image/png"
        "webp" -> "image/webp"
        else -> "image/jpeg"
    }

    override fun query(uri: Uri, p: Array<out String>?, s: String?, a: Array<out String>?, o: String?): Cursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun update(uri: Uri, v: ContentValues?, s: String?, a: Array<out String>?): Int = 0
    override fun delete(uri: Uri, s: String?, a: Array<out String>?): Int = 0

    companion object {
        const val AUTHORITY = "app.gecko.artwork"
        private val SAFE_NAME = Regex("[A-Za-z0-9._-]{1,128}")

        fun widgetUri(name: String): Uri = Uri.parse("content://$AUTHORITY/w/$name")

        fun uri(name: String?): Uri? =
            name?.takeIf { SAFE_NAME.matches(it) }?.let { Uri.parse("content://$AUTHORITY/$it") }
    }
}
