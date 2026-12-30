package net.meowops.purrlor

import android.content.Context
import org.json.JSONObject
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.MessagingReceiver
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage

/** What the phone's UnifiedPush app tells us, also while the app is closed. None of it starts the screens. */
class PushReceiver : MessagingReceiver() {
    override fun onNewEndpoint(context: Context, endpoint: PushEndpoint, instance: String) {
        val keys = endpoint.pubKeySet ?: return
        if (!Push.wanted(context)) return
        val body = JSONObject().put("endpoint", endpoint.url).put("p256dh", keys.pubKey).put("auth", keys.auth)
        val more = goAsync()
        Thread {
            Push.tell(context.applicationContext, "PUT", body)
            more?.finish()
        }.start()
    }

    override fun onMessage(context: Context, message: PushMessage, instance: String) {
        // What isn't encrypted to us isn't from our server.
        if (!message.decrypted || !Push.wanted(context)) return
        val notice = try {
            JSONObject(String(message.content, Charsets.UTF_8))
        } catch (ignored: Exception) {
            return
        }
        Notifier.show(context, notice)
    }

    override fun onRegistrationFailed(context: Context, reason: FailedReason, instance: String) {
        android.util.Log.w("purrlor", "no push: $reason")
    }

    override fun onUnregistered(context: Context, instance: String) {
        val more = goAsync()
        Thread {
            Push.tell(context.applicationContext, "DELETE", null)
            more?.finish()
        }.start()
    }
}
