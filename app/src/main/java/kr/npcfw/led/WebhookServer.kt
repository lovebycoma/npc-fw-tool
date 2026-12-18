package kr.npcfw.led

import android.util.Log
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStream
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.URLDecoder
import java.util.concurrent.Executors

/**
 * Optional local HTTP server, so a home-automation box on the same network can set the LEDs.
 *
 * Deliberately tiny and hand-written (no dependency): it answers GET/POST on `/led`, `/off` and `/status` and
 * nothing else. It is off by default. A token is required — the terminal sits on a shop network, so an
 * unauthenticated endpoint that can blink a payment terminal's lights is not acceptable. The token is compared in
 * constant time and may also be given as `Authorization: Bearer <token>`.
 *
 *   GET /led?zone=ic&color=red&duration=500&token=...
 *   GET /off?zone=all&token=...
 *   GET /status?token=...
 */
class WebhookServer(private val port: Int, private val token: String) {
    private var socket: ServerSocket? = null
    private val pool = Executors.newFixedThreadPool(2)
    @Volatile private var running = false

    fun start() {
        if (running) return
        running = true
        Thread {
            try {
                val s = ServerSocket(port)
                socket = s
                Log.i(TAG, "webhook listening on $port")
                while (running) {
                    val c = try {
                        s.accept()
                    } catch (e: Exception) {
                        if (running) Log.w(TAG, "accept: ${e.message}")
                        break
                    }
                    pool.execute { handle(c) }
                }
            } catch (e: Exception) {
                Log.w(TAG, "webhook could not start: ${e.message}")
                running = false
            }
        }.apply { isDaemon = true; name = "npc-led-http" }.start()
    }

    fun stop() {
        running = false
        try {
            socket?.close()
        } catch (_: Exception) {
        }
        socket = null
    }

    fun isRunning(): Boolean = running

    private fun handle(client: Socket) {
        client.use { c ->
            c.soTimeout = 5000
            try {
                val r = BufferedReader(InputStreamReader(c.getInputStream()))
                val request = r.readLine() ?: return
                val parts = request.split(' ')
                if (parts.size < 2) return respond(c.getOutputStream(), 400, "bad request")
                val method = parts[0]
                if (method != "GET" && method != "POST") return respond(c.getOutputStream(), 405, "method not allowed")
                // Headers: we only care about the bearer token.
                var bearer: String? = null
                while (true) {
                    val line = r.readLine() ?: break
                    if (line.isEmpty()) break
                    if (line.startsWith("Authorization:", true)) {
                        bearer = line.substringAfter(':').trim().removePrefix("Bearer ").trim()
                    }
                }
                val path = parts[1].substringBefore('?')
                val query = parseQuery(parts[1].substringAfter('?', ""))
                val given = bearer ?: query["token"] ?: ""
                if (!constantTimeEquals(given, token)) {
                    Log.w(TAG, "webhook: wrong token from ${c.inetAddress?.hostAddress}")
                    return respond(c.getOutputStream(), 401, "unauthorized")
                }
                if (!Led.hasRoot()) return respond(c.getOutputStream(), 503, "no root")

                when (path) {
                    "/led", "/off" -> {
                        val get = { k: String -> if (path == "/off" && k == "color") "off" else query[k] }
                        LedCommand.parse(get).fold(
                            onSuccess = { cmd ->
                                if (cmd.apply()) respond(c.getOutputStream(), 200, "ok $cmd")
                                else respond(c.getOutputStream(), 500, "write failed")
                            },
                            onFailure = { respond(c.getOutputStream(), 400, it.message ?: "bad request") },
                        )
                    }
                    "/status" -> {
                        val body = Led.snapshot().entries.joinToString(",\n") { "  \"${it.key}\": ${it.value}" }
                        respond(c.getOutputStream(), 200, "{\n$body\n}", "application/json")
                    }
                    else -> respond(c.getOutputStream(), 404, "not found")
                }
            } catch (e: Exception) {
                Log.w(TAG, "webhook request: ${e.message}")
            }
        }
    }

    private fun respond(out: OutputStream, code: Int, body: String, type: String = "text/plain; charset=utf-8") {
        val bytes = body.toByteArray()
        val head = "HTTP/1.1 $code ${reason(code)}\r\nContent-Type: $type\r\nContent-Length: ${bytes.size}\r\nConnection: close\r\n\r\n"
        out.write(head.toByteArray())
        out.write(bytes)
        out.flush()
    }

    private fun reason(code: Int) = when (code) {
        200 -> "OK"
        400 -> "Bad Request"
        401 -> "Unauthorized"
        404 -> "Not Found"
        405 -> "Method Not Allowed"
        500 -> "Internal Server Error"
        503 -> "Service Unavailable"
        else -> "Error"
    }

    private fun parseQuery(q: String): Map<String, String> = q.split('&')
        .filter { it.isNotEmpty() }
        .mapNotNull {
            val k = it.substringBefore('=')
            val v = it.substringAfter('=', "")
            if (k.isEmpty()) null else k to URLDecoder.decode(v, "UTF-8")
        }
        .toMap()

    companion object {
        private const val TAG = "npc-led"

        /** Compares without leaking the position of the first difference. */
        fun constantTimeEquals(a: String, b: String): Boolean {
            if (b.isEmpty()) return false
            val x = a.toByteArray()
            val y = b.toByteArray()
            var diff = x.size xor y.size
            for (i in x.indices) {
                diff = diff or (x[i].toInt() xor y[i % y.size.coerceAtLeast(1)].toInt())
            }
            return diff == 0
        }

        /** This device's addresses on the local network, for showing the webhook URL. */
        fun localAddresses(): List<String> = try {
            NetworkInterface.getNetworkInterfaces().toList()
                .filter { it.isUp && !it.isLoopback }
                .flatMap { it.inetAddresses.toList() }
                .filter { !it.isLoopbackAddress && it is InetAddress && it.hostAddress?.contains(':') == false }
                .mapNotNull { it.hostAddress }
        } catch (_: Exception) {
            emptyList()
        }
    }
}
