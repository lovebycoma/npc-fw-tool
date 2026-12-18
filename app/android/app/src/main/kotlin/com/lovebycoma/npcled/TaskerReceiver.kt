package com.lovebycoma.npcled

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/**
 * Broadcast interface for automation apps (Tasker "Send Intent", `am broadcast`).
 *
 *   action com.lovebycoma.npcled.SET      extras: token, zone, color, r, g, b, brightness, duration
 *   action com.lovebycoma.npcled.OFF      extras: token, zone
 *
 * Extras may be strings or integers (Tasker sends strings). Result code 0 = done; result data is a short message.
 *
 * Gated by the token shown in the app (same as the webhook's), not by a permission: Tasker cannot hold a permission
 * it does not declare, and a `normal` one is granted to any app that asks.
 */
class TaskerReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        if (action != ACTION_SET && action != ACTION_OFF) return
        val get = { key: String -> intent.extras?.get(key)?.toString() }
        val token = LedService.prefs(context).getString(LedService.KEY_TOKEN, "") ?: ""
        if (!WebhookServer.constantTimeEquals(get("token") ?: "", token)) {
            Log.w(TAG, "broadcast without a valid token ignored")
            setResult(1, context.getString(R.string.err_token_wrong), null)
            return
        }
        val parsed = when (action) {
            ACTION_SET -> LedCommand.parse(get)
            else -> LedCommand.parse { key -> if (key == "color") "off" else get(key) }
        }
        // The root shell may take seconds; finish the broadcast from a worker thread.
        val pending = goAsync()
        Thread {
            try {
                val (code, msg) = parsed.fold(
                    onSuccess = { cmd ->
                        when {
                            !Led.hasRoot() -> 1 to context.getString(R.string.err_no_root)
                            cmd.apply() -> 0 to "ok: $cmd"
                            else -> 1 to context.getString(R.string.err_write)
                        }
                    },
                    onFailure = { 1 to (it.message ?: "bad request") },
                )
                Log.i(TAG, msg)
                pending.setResult(code, msg, null)
            } finally {
                pending.finish()
            }
        }.apply { isDaemon = true; name = "npc-led-broadcast" }.start()
    }

    companion object {
        private const val TAG = "npc-led"
        const val ACTION_SET = "com.lovebycoma.npcled.SET"
        const val ACTION_OFF = "com.lovebycoma.npcled.OFF"
    }
}
