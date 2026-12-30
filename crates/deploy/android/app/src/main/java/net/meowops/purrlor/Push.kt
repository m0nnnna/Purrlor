package net.meowops.purrlor

import android.content.Context
import org.json.JSONObject
import org.unifiedpush.android.connector.UnifiedPush
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/**
 * Being woken while the app is closed: the phone's UnifiedPush app gives an address, which the server is told
 * (docs/protocol.md, "Push") with the session the Rust side keeps.
 */
object Push {
    private const val PREFS = "purrlor-push"

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** Whether the person turned notifications on. */
    fun wanted(context: Context) = prefs(context).getBoolean("wanted", false)

    fun setWanted(context: Context, on: Boolean) = prefs(context).edit().putBoolean("wanted", on).apply()

    fun distributor(context: Context) = UnifiedPush.getDistributors(context).isNotEmpty()

    fun register(activity: PurrlorActivity, key: String?) {
        val go: () -> Unit = {
            try {
                UnifiedPush.register(activity, vapid = key)
            } catch (e: Exception) {
                android.util.Log.w("purrlor", "no push: ${e.javaClass.simpleName}")
            }
        }
        if (UnifiedPush.getSavedDistributor(activity) != null) return go()
        // The one the person chose for the phone, or else the first there is.
        UnifiedPush.tryUseCurrentOrDefaultDistributor(activity) { chosen ->
            if (!chosen) UnifiedPush.getDistributors(activity).firstOrNull()?.let { UnifiedPush.saveDistributor(activity, it) }
            if (UnifiedPush.getSavedDistributor(activity) != null) go()
        }
    }

    fun unregister(context: Context) {
        UnifiedPush.unregister(context)
        Thread { tell(context, "DELETE", null) }.start()
    }

    /** Asks the server's `push/subscription`. Call off the main thread. */
    fun tell(context: Context, method: String, body: JSONObject?) {
        try {
            val session = JSONObject(File(context.filesDir, "session.json").readText())
            val connection = URL(session.getString("origin") + "/api/v1/push/subscription").openConnection() as HttpURLConnection
            try {
                connection.requestMethod = method
                connection.connectTimeout = 8000
                connection.readTimeout = 8000
                connection.instanceFollowRedirects = false
                connection.setRequestProperty("authorization", "Bearer " + session.getString("token"))
                if (body != null) {
                    connection.doOutput = true
                    connection.setRequestProperty("content-type", "application/json")
                    connection.outputStream.use { it.write(body.toString().toByteArray()) }
                }
                val status = connection.responseCode
                if (status >= 300) android.util.Log.w("purrlor", "the server didn't take the push address: $status")
            } finally {
                connection.disconnect()
            }
        } catch (e: Exception) {
            // Signed out, or no network. It is told again the next time the app is opened.
            android.util.Log.w("purrlor", "the server wasn't told the push address: ${e.javaClass.simpleName}")
        }
    }
}
