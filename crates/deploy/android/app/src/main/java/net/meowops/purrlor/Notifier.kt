package net.meowops.purrlor

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import org.json.JSONObject

/** Shows what the server says to show, and opens the right place when one is tapped. */
object Notifier {
    // The ids are the old app's, so that what someone chose for them in the phone's settings stays.
    const val CHANNEL_MESSAGES = "messages"
    const val CHANNEL_CALL = "call"
    /** Extra on the launch intent: the place in the app, a path. */
    const val EXTRA_URL = "net.meowops.purrlor.URL"

    fun createChannels(context: Context) {
        if (Build.VERSION.SDK_INT < 26) return
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL_MESSAGES, context.getString(R.string.channelMessages), NotificationManager.IMPORTANCE_HIGH))
        manager.createNotificationChannel(NotificationChannel(CHANNEL_CALL, context.getString(R.string.channelCall), NotificationManager.IMPORTANCE_LOW))
    }

    fun allowed(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return false
        return NotificationManagerCompat.from(context).areNotificationsEnabled()
    }

    /** A notice as the server sends it (docs/protocol.md): {title, body, url, tag, quiet}. */
    fun show(context: Context, notice: JSONObject) {
        val title = notice.optString("title")
        if (title.isEmpty() || !allowed(context)) return
        createChannels(context)
        val body = notice.optString("body")
        // Notices with the same tag replace each other: one for each conversation.
        val tag = notice.optString("tag").ifEmpty { "purrlor" }
        val quiet = notice.optBoolean("quiet")
        val open = Intent(context, PurrlorActivity::class.java)
            .setAction(Intent.ACTION_MAIN)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            .putExtra(EXTRA_URL, notice.optString("url"))
        val pending = PendingIntent.getActivity(context, tag.hashCode(), open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        val notification = NotificationCompat.Builder(context, CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(pending)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            // One that only brings another up to date makes no sound and doesn't pop up again.
            .setOnlyAlertOnce(quiet)
            .setSilent(quiet)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(tag, 1, notification)
        } catch (ignored: SecurityException) {
            // The permission was taken away just now.
        }
    }

    fun close(context: Context, tags: List<String>) {
        val manager = NotificationManagerCompat.from(context)
        tags.forEach { manager.cancel(it, 1) }
    }

    fun closeAll(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java)
        if (Build.VERSION.SDK_INT >= 23) manager.activeNotifications.filter { it.notification.channelId() == CHANNEL_MESSAGES }.forEach { manager.cancel(it.tag, it.id) }
    }

    private fun android.app.Notification.channelId() = if (Build.VERSION.SDK_INT >= 26) channelId else CHANNEL_MESSAGES
}
