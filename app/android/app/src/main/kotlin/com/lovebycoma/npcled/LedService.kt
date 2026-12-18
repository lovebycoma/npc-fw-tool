package com.lovebycoma.npcled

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
 * The service does nothing when the webhook is off; the Tasker broadcast path needs no service at all.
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
        val port = prefs.getInt(KEY_PORT, DEFAULT_PORT)
        val token = prefs.getString(KEY_TOKEN, "") ?: ""
        // Started with startForegroundService: must enter the foreground even when about to stop.
        startForeground(NOTIF_ID, notification(getString(R.string.notif_text, port)))
        if (!prefs.getBoolean(KEY_WEBHOOK, false) || token.length < 8) {
            // Never listen without a token.
            prefs.edit { putBoolean(KEY_WEBHOOK, false) }
            return stop()
        }
        val cur = server
        if (cur != null && cur.isRunning() && cur.port == port && cur.token == token) return START_STICKY
        // New or changed settings: replace the server.
        cur?.stop()
        server = null
        val s = WebhookServer(port, token)
        try {
            s.start()
        } catch (e: Exception) {
            s.stop()
            prefs.edit {
                putBoolean(KEY_WEBHOOK, false)
                putString(KEY_ERROR, getString(R.string.err_bind, port))
            }
            return stop()
        }
        prefs.edit { remove(KEY_ERROR) }
        server = s
        return START_STICKY
    }

    private fun stop(): Int {
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        return START_NOT_STICKY
    }

    private fun notification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) Notification.Builder(this, CHANNEL) else @Suppress("DEPRECATION") Notification.Builder(this)
        return b.setContentTitle(getString(R.string.notif_title))
            .setContentText(text)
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
        /** Last reason the webhook was switched off by the service (shown in the app). */
        const val KEY_ERROR = "webhook_error"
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
