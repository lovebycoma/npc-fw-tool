package com.lovebycoma.npcled

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * After boot: brings the webhook back and restores the last colour if the user asked for it.
 * The prior art's root helper had to be started by hand after every boot; here the app is the helper.
 * Only BOOT_COMPLETED: it is a protected broadcast, so no other app can trigger this.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        LedService.sync(context)
        val prefs = LedService.prefs(context)
        if (!prefs.getBoolean(KEY_RESTORE, false)) return
        val r = prefs.getInt(MainActivity.KEY_LAST_R, 0)
        val g = prefs.getInt(MainActivity.KEY_LAST_G, 0)
        val b = prefs.getInt(MainActivity.KEY_LAST_B, 0)
        if ((r or g or b) == 0) return
        // goAsync keeps the process alive while su starts (the receiver has about 10 s).
        val pending = goAsync()
        Thread {
            try {
                // Give Magisk's daemon a moment after boot.
                Thread.sleep(1500)
                Led.Zone.entries.forEach { Led.setZone(it, r, g, b) }
            } finally {
                pending.finish()
            }
        }.apply { isDaemon = true; name = "npc-led-boot" }.start()
    }

    companion object {
        const val KEY_RESTORE = "restore_on_boot"
    }
}
