package kr.npcfw.led

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Brings the webhook back after a reboot, and restores the LED state the user left set.
 *
 * The prior art's root helper had to be started by hand after every boot; here the app itself is the helper, so a
 * boot receiver is enough.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != "android.intent.action.QUICKBOOT_POWERON") return
        LedService.sync(context)
        val prefs = LedService.prefs(context)
        if (prefs.getBoolean(KEY_RESTORE, false)) {
            val r = prefs.getInt("last_r", 0)
            val g = prefs.getInt("last_g", 0)
            val b = prefs.getInt("last_b", 0)
            if (r or g or b != 0) {
                Thread {
                    // Give Magisk's root daemon a moment after boot before asking for su.
                    Thread.sleep(5000)
                    Led.Zone.entries.forEach { Led.setZone(it, r, g, b) }
                }.apply { isDaemon = true }.start()
            }
        }
    }

    companion object {
        const val KEY_RESTORE = "restore_on_boot"
    }
}
