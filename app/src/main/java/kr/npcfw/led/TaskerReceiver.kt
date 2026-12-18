package kr.npcfw.led

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/**
 * Broadcast interface for automation apps (Tasker's "Send Intent" action and `am broadcast`).
 *
 *   action kr.npcfw.led.SET      extras: zone, color, r, g, b, brightness, duration
 *   action kr.npcfw.led.OFF      extras: zone
 *
 * Extras may be strings or integers; Tasker sends strings. The result code is 0 on success and the result data
 * carries a short message, so a Tasker "Send Intent" with "Expect Result" sees what happened.
 *
 * The receiver is not exported to arbitrary callers without a permission: a terminal app or an automation app the
 * user installed may hold it, but a random app may not switch the terminal's indicator LEDs.
 */
class TaskerReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        val get = { key: String -> intent.extras?.get(key)?.toString() }
        val result = when (action) {
            ACTION_SET -> LedCommand.parse(get)
            ACTION_OFF -> LedCommand.parse { key -> if (key == "color") "off" else get(key) }
            else -> {
                Log.w(TAG, "unknown action $action")
                return
            }
        }
        val msg = result.fold(
            onSuccess = { cmd ->
                if (!Led.hasRoot()) {
                    setResult(1, context.getString(R.string.err_no_root), null)
                    return
                }
                if (cmd.apply()) "ok: $cmd" else context.getString(R.string.err_write)
            },
            onFailure = { it.message ?: "bad request" },
        )
        val ok = msg.startsWith("ok")
        Log.i(TAG, msg)
        setResult(if (ok) 0 else 1, msg, null)
    }

    companion object {
        private const val TAG = "npc-led"
        const val ACTION_SET = "kr.npcfw.led.SET"
        const val ACTION_OFF = "kr.npcfw.led.OFF"
    }
}
