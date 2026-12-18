package kr.npcfw.led

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.os.Build
import android.os.IBinder
import androidx.core.content.edit

/**
 * Keeps the webhook server alive while it is switched on. A foreground service is the only way Android lets a
 * socket stay open in the background; the notification is also where the user sees that the terminal is listening.
 *
 * The service does nothing when the webhook is off — the Tasker broadcast path needs no service at all.
 */
class LedService : Service() {
    private var server: WebhookServer? = null

    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val ch = NotificationChannel(CHANNEL, getString(R.string.notif_channel), NotificationManager.IMPORTANCE_LOW)
            ch.setShowBadge(false)
            getSystemService(NotificationManager::class.java).createNotificationChannel(ch)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val prefs = prefs(this)
        if (!prefs.getBoolean(KEY_WEBHOOK, false)) {
            stopSelf()
            return START_NOT_STICKY
        }
        val port = prefs.getInt(KEY_PORT, DEFAULT_PORT)
        val token = prefs.getString(KEY_TOKEN, "") ?: ""
        if (token.isEmpty()) {
            // Refuse to listen without a token rather than exposing the LEDs to the network.
            prefs.edit { putBoolean(KEY_WEBHOOK, false) }
            stopSelf()
            return START_NOT_STICKY
        }
        startForeground(NOTIF_ID, notification(port))
        if (server?.isRunning() != true) {
            server = WebhookServer(port, token).also { it.start() }
        }
        return START_STICKY
    }

    private fun notification(port: Int): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) Notification.Builder(this, CHANNEL) else @Suppress("DEPRECATION") Notification.Builder(this)
        return b.setContentTitle(getString(R.string.notif_title))
            .setContentText(getString(R.string.notif_text, port))
            .setSmallIcon(android.R.drawable.presence_online)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
    }

    override fun onDestroy() {
        server?.stop()
        server = null
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        private const val CHANNEL = "webhook"
        private const val NOTIF_ID = 1
        const val PREFS = "npc-led"
        const val KEY_WEBHOOK = "webhook_enabled"
        const val KEY_PORT = "webhook_port"
        const val KEY_TOKEN = "webhook_token"
        const val DEFAULT_PORT = 8787

        fun prefs(c: Context): SharedPreferences = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

        /** Starts or stops the service to match the stored setting. */
        fun sync(c: Context) {
            val on = prefs(c).getBoolean(KEY_WEBHOOK, false)
            val i = Intent(c, LedService::class.java)
            if (on) {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) c.startForegroundService(i) else c.startService(i)
            } else {
                c.stopService(i)
            }
        }
    }
}
