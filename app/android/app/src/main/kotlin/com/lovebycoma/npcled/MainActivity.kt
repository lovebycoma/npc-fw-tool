package com.lovebycoma.npcled

import android.os.Handler
import android.os.Looper
import androidx.core.content.edit
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.security.SecureRandom
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Hosts the Flutter UI (lib/) and answers its calls on [CHANNEL]. Every call runs on one background thread, in order
 * (the root shell can take seconds); replies go back on the main thread, as the channel requires.
 *
 * Calls: status, set {zones, r, g, b}, test, webhook {on, port, token}, save {port?, token?}, restore {on}.
 * `set` and `test` reply null on success or an error code (`no_root`, `write`) that the UI translates.
 */
class MainActivity : FlutterActivity() {
    private lateinit var worker: ExecutorService
    private val main = Handler(Looper.getMainLooper())

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        worker = Executors.newSingleThreadExecutor { r -> Thread(r, "npc-led-ui").apply { isDaemon = true } }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, CHANNEL).setMethodCallHandler { call, result ->
            if (call.method !in METHODS) return@setMethodCallHandler result.notImplemented()
            worker.execute {
                try {
                    val reply = handle(call)
                    main.post { result.success(reply) }
                } catch (e: Exception) {
                    main.post { result.error("failed", e.message, null) }
                }
            }
        }
    }

    private fun handle(call: MethodCall): Any? {
        val prefs = LedService.prefs(this)
        return when (call.method) {
            "status" -> status()
            "set" -> {
                val zones = call.argument<List<String>>("zones").orEmpty().mapNotNull { Led.Zone.of(it) }
                val r = call.argument<Int>("r") ?: 0
                val g = call.argument<Int>("g") ?: 0
                val b = call.argument<Int>("b") ?: 0
                // BootReceiver restores this colour.
                prefs.edit {
                    putInt(KEY_LAST_R, r)
                    putInt(KEY_LAST_G, g)
                    putInt(KEY_LAST_B, b)
                }
                when {
                    !Led.hasRoot() -> "no_root"
                    !zones.all { Led.setZone(it, r, g, b) } -> "write"
                    else -> null
                }
            }
            "test" -> test()
            "webhook" -> {
                val on = call.argument<Boolean>("on") ?: false
                prefs.edit {
                    putBoolean(LedService.KEY_WEBHOOK, on)
                    call.argument<Int>("port")?.takeIf(::validPort)?.let { putInt(LedService.KEY_PORT, it) }
                    call.argument<String>("token")?.takeIf(::validToken)?.let { putString(LedService.KEY_TOKEN, it) }
                    remove(LedService.KEY_ERROR)
                }
                LedService.sync(this)
                null
            }
            "save" -> {
                // A token edited without toggling the webhook (Tasker uses it too); a running webhook picks it up.
                val port = call.argument<Int>("port")?.takeIf(::validPort)
                val token = call.argument<String>("token")?.takeIf(::validToken)
                val changed = (port != null && port != prefs.getInt(LedService.KEY_PORT, LedService.DEFAULT_PORT)) ||
                    (token != null && token != prefs.getString(LedService.KEY_TOKEN, ""))
                if (changed) {
                    prefs.edit {
                        port?.let { putInt(LedService.KEY_PORT, it) }
                        token?.let { putString(LedService.KEY_TOKEN, it) }
                    }
                    LedService.sync(this)
                }
                null
            }
            "restore" -> {
                prefs.edit { putBoolean(BootReceiver.KEY_RESTORE, call.argument<Boolean>("on") ?: false) }
                null
            }
            else -> null
        }
    }

    /** Root, LED channels (value and maximum per sysfs node), settings and this device's addresses. */
    private fun status(): Map<String, Any?> {
        val prefs = LedService.prefs(this)
        if (prefs.getString(LedService.KEY_TOKEN, "").isNullOrEmpty()) {
            prefs.edit { putString(LedService.KEY_TOKEN, newToken()) }
        }
        val root = Led.hasRoot()
        val value = if (root) Led.snapshot() else emptyMap()
        val max = Led.channels.filter { it.node in value }.associate { it.node to Led.maxBrightness(it) }
        return mapOf(
            "root" to root,
            "value" to value,
            "max" to max,
            "addresses" to WebhookServer.localAddresses(),
            "webhook" to prefs.getBoolean(LedService.KEY_WEBHOOK, false),
            "port" to prefs.getInt(LedService.KEY_PORT, LedService.DEFAULT_PORT),
            "token" to prefs.getString(LedService.KEY_TOKEN, ""),
            "restore" to prefs.getBoolean(BootReceiver.KEY_RESTORE, false),
            "error" to prefs.getString(LedService.KEY_ERROR, null),
            "last" to listOf(prefs.getInt(KEY_LAST_R, 0), prefs.getInt(KEY_LAST_G, 0), prefs.getInt(KEY_LAST_B, 0)),
        )
    }

    /** Lights each colour of each zone briefly, then leaves everything off. */
    private fun test(): String? {
        if (!Led.hasRoot()) return "no_root"
        var ok = true
        for (zone in Led.Zone.entries) {
            for (c in Led.Color.entries) {
                val r = if (c == Led.Color.RED) 255 else 0
                val g = if (c == Led.Color.GREEN) 255 else 0
                val b = if (c == Led.Color.BLUE) 255 else 0
                ok = Led.setZone(zone, r, g, b) && ok
                Thread.sleep(400)
            }
            ok = Led.off(zone) && ok
        }
        return if (ok) null else "write"
    }

    override fun onDestroy() {
        if (::worker.isInitialized) worker.shutdown()
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL = "com.lovebycoma.npcled/led"
        private val METHODS = setOf("status", "set", "test", "webhook", "save", "restore")
        const val KEY_LAST_R = "last_r"
        const val KEY_LAST_G = "last_g"
        const val KEY_LAST_B = "last_b"

        fun validPort(p: Int) = p in 1024..65535

        fun validToken(t: String) = t.length >= 8

        private fun newToken(): String {
            val bytes = ByteArray(12)
            SecureRandom().nextBytes(bytes)
            return bytes.joinToString("") { "%02x".format(it) }
        }
    }
}
