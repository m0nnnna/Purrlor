package net.meowops.purrlor

import android.Manifest
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/**
 * Runs while a call is going on (src/android.rs says when), so Android keeps the microphone, the camera and the
 * connection alive when Purrlor leaves the screen. Its notification brings the call back.
 */
class CallService : Service() {
    private var muted = false
    private var type = -1

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_MUTE -> PurrlorActivity.callAction("mute")
            ACTION_LEAVE -> PurrlorActivity.callAction("leave")
            else -> {
                muted = intent?.getBooleanExtra(EXTRA_MUTED, false) ?: false
                Notifier.createChannels(this)
                val now = types(intent?.getBooleanExtra(EXTRA_CAMERA, false) ?: false)
                try {
                    // Again only when what it uses has changed: the app may be in the background, where a new
                    // start isn't allowed but its notification can still be brought up to date.
                    if (now == type) {
                        getSystemService(NotificationManager::class.java).notify(ID, build())
                    } else {
                        ServiceCompat.startForeground(this, ID, build(), now)
                        type = now
                    }
                } catch (e: RuntimeException) {
                    // Not allowed right now. The call still works while Purrlor is on the screen.
                    android.util.Log.w("purrlor", "no call service: ${e.javaClass.simpleName}")
                    if (type == -1) stopSelf()
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun types(camera: Boolean): Int {
        if (Build.VERSION.SDK_INT < 30) return 0
        fun may(permission: String) = checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED
        var found = 0
        if (may(Manifest.permission.RECORD_AUDIO)) found = found or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        if (camera && may(Manifest.permission.CAMERA)) found = found or ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
        return if (found == 0) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else found
    }

    private fun action(name: String): PendingIntent =
        PendingIntent.getService(this, 0, Intent(this, CallService::class.java).setAction(name), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)

    private fun build(): android.app.Notification {
        val open = Intent(this, PurrlorActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val pending = PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, Notifier.CHANNEL_CALL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(getString(R.string.callOngoing))
            .setContentText(getString(R.string.callTapToReturn))
            .setContentIntent(pending)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(0, getString(if (muted) R.string.callUnmute else R.string.callMute), action(ACTION_MUTE))
            .addAction(0, getString(R.string.callLeave), action(ACTION_LEAVE))
            .build()
    }

    /** Swiped away from the recent apps: the call ends with the app. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        stopSelf()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private const val ID = 2
        private const val ACTION_MUTE = "net.meowops.purrlor.CALL_MUTE"
        private const val ACTION_LEAVE = "net.meowops.purrlor.CALL_LEAVE"
        private const val EXTRA_MUTED = "muted"
        private const val EXTRA_CAMERA = "camera"

        fun update(context: Context, on: Boolean, muted: Boolean, camera: Boolean) {
            val intent = Intent(context, CallService::class.java).putExtra(EXTRA_MUTED, muted).putExtra(EXTRA_CAMERA, camera)
            try {
                if (on) context.startService(intent) else context.stopService(intent)
            } catch (e: IllegalStateException) {
                // Not allowed from the background: it runs already, or there is no call to keep.
                android.util.Log.w("purrlor", "no call service: ${e.javaClass.simpleName}")
            }
        }
    }
}
