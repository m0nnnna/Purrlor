package net.meowops.purrlor

import android.app.DownloadManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** Files in and out: what is shared into the app, and what is saved to Downloads. */
object Files {
    /** At most this many at once, as in a message (MAX_FILES). */
    private const val MOST = 10

    /** A name from someone else says nothing about where. */
    fun clean(name: String?): String =
        (name ?: "").map { if (it.isISOControl() || it in "/\\:*?\"<>|") '_' else it }.joinToString("").trim().trimStart('.').take(120).ifEmpty { "file" }

    /**
     * What another app sent, with its files copied to where the screens can read them. Slow: call off the main
     * thread.
     */
    fun shared(context: Context, intent: Intent): JSONObject {
        val folder = File(context.cacheDir, "shared")
        // Only the last thing shared is kept.
        folder.deleteRecursively()
        folder.mkdirs()
        @Suppress("DEPRECATION")
        val streams: List<Uri> = if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        } else {
            listOfNotNull(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
        }
        val files = JSONArray()
        val stamp = System.currentTimeMillis()
        streams.take(MOST).forEachIndexed { number, uri ->
            // Only what another app hands out by its own permission. A file:// path, or one of our own providers,
            // could name our own private files, the session among them.
            if (uri.scheme != "content" || uri.authority?.substringAfter('@')?.startsWith(context.packageName) != false) return@forEachIndexed
            try {
                val id = "$stamp-$number"
                val copy = File(folder, id)
                context.contentResolver.openInputStream(uri)?.use { from -> copy.outputStream().use { from.copyTo(it) } } ?: return@forEachIndexed
                var name: String? = null
                context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                    if (it.moveToFirst()) name = it.getString(0)
                }
                val kind = context.contentResolver.getType(uri) ?: intent.type?.takeUnless { it.contains('*') } ?: "application/octet-stream"
                val end = MimeTypeMap.getSingleton().getExtensionFromMimeType(kind)
                files.put(JSONObject().put("id", id).put("name", clean(name ?: "shared${end?.let { ".$it" } ?: ""}")).put("type", kind).put("size", copy.length()))
            } catch (e: Exception) {
                android.util.Log.w("purrlor", "a shared file couldn't be read: ${e.javaClass.simpleName}")
            }
        }
        return JSONObject()
            .put("subject", intent.getCharSequenceExtra(Intent.EXTRA_SUBJECT)?.toString() ?: "")
            .put("text", intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() ?: "")
            .put("files", files)
    }

    /** A file on the server, which the phone's own downloader fetches. */
    fun download(context: Context, url: String, name: String) {
        val address = Uri.parse(url)
        if (address.scheme != "https" && address.scheme != "http") throw IllegalArgumentException()
        val file = clean(name.ifEmpty { address.lastPathSegment })
        val request = DownloadManager.Request(address)
            .setTitle(file)
            .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
            .setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, file)
        context.getSystemService(DownloadManager::class.java).enqueue(request)
    }

    /** A file the Rust side opened (one of a DM), from our cache into Downloads. */
    fun save(context: Context, path: String, name: String) {
        val from = File(path)
        require(from.canonicalPath.startsWith(context.cacheDir.canonicalPath + "/"))
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                val about = ContentValues().apply {
                    put(MediaStore.Downloads.DISPLAY_NAME, clean(name))
                    MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase())?.let { put(MediaStore.Downloads.MIME_TYPE, it) }
                }
                val to = context.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, about) ?: throw java.io.IOException()
                context.contentResolver.openOutputStream(to)!!.use { out -> from.inputStream().use { it.copyTo(out) } }
            } else {
                val folder = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
                folder.mkdirs()
                val whole = clean(name)
                val stem = whole.substringBeforeLast('.')
                val end = whole.substring(stem.length)
                val to = generateSequence(0) { it + 1 }.map { File(folder, if (it == 0) whole else "$stem ($it)$end") }.first { !it.exists() }
                from.copyTo(to)
            }
        } finally {
            from.delete()
        }
    }
}
