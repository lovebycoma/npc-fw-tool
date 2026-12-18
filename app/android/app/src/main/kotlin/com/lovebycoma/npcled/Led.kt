package com.lovebycoma.npcled

import android.util.Log
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * Indicator LEDs as Linux LED-class channels under /sys/class/leds: three zones (front, IC slot, MSR slot) x RGB.
 * An app cannot write `brightness`, so everything goes through one long-lived root shell (the Magisk build pre-grants
 * root to this app; `su` per write would cost tens of ms). Every command has a timeout and its exit status is
 * checked. Blocking: never call from the main thread.
 *
 * Not yet checked on real hardware.
 */
object Led {
    private const val TAG = "npc-led"
    private const val BASE = "/sys/class/leds"
    /** Per command; a sysfs node answers at once, so this only catches a stuck shell. */
    private const val CMD_TIMEOUT_MS = 3000L
    /** Opening `su` may wait for Magisk. */
    private const val SU_TIMEOUT_MS = 8000L

    enum class Zone(val id: String, val suffix: String) {
        FRONT("front", ""),
        IC("ic", "_ic"),
        MSR("msr", "_msr");

        companion object {
            fun of(id: String?): Zone? = entries.firstOrNull { it.id.equals(id, true) }
        }
    }

    enum class Color(val id: String) { RED("red"), GREEN("green"), BLUE("blue") }

    /** One sysfs LED channel, e.g. `red_ic`. */
    data class Channel(val zone: Zone, val color: Color) {
        val node: String get() = color.id + zone.suffix
        val dir: String get() = "$BASE/$node"
    }

    val channels: List<Channel> = Zone.entries.flatMap { z -> Color.entries.map { c -> Channel(z, c) } }

    private val maxCache = ConcurrentHashMap<String, Int>()

    /** Bumped on every write to a zone; a delayed "off" fires only if nothing was written since. */
    private val generation = ConcurrentHashMap<Zone, Long>()

    /** One thread for all delayed "off" timers. */
    val timers: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "npc-led-timer").apply { isDaemon = true }
    }

    /** Reads shell output, so a stuck read can be abandoned (closing the shell ends it). */
    private val reader = Executors.newSingleThreadExecutor { r -> Thread(r, "npc-led-shell").apply { isDaemon = true } }

    // ------------------------------------------------------------ root shell ---

    private var shell: Process? = null
    private var out: OutputStreamWriter? = null
    private var inp: BufferedReader? = null

    /** Opens the root shell if needed. Returns false when root is not available. */
    @Synchronized
    private fun ensureShell(): Boolean {
        shell?.let { if (it.isAlive) return true }
        close()
        return try {
            val p = ProcessBuilder("su").redirectErrorStream(true).start()
            out = OutputStreamWriter(p.outputStream)
            inp = BufferedReader(InputStreamReader(p.inputStream))
            shell = p
            // Confirm the shell really is root before trusting it.
            val who = run("id -u", SU_TIMEOUT_MS) ?: return false.also { close() }
            if (who.trim() != "0") {
                Log.w(TAG, "shell is not root (uid ${who.trim()})")
                close()
                false
            } else {
                true
            }
        } catch (e: Exception) {
            Log.w(TAG, "su not available: ${e.message}")
            close()
            false
        }
    }

    /** Runs one command; its output if it exited 0, else null. A timeout closes the shell (the next call reopens it). */
    @Synchronized
    private fun run(cmd: String, timeoutMs: Long = CMD_TIMEOUT_MS): String? {
        val w = out ?: return null
        val r = inp ?: return null
        val marker = "__npc_${System.nanoTime()}__"
        return try {
            // Save the status first: the blank echo ends an unterminated last line.
            w.write("$cmd\n__s=\$?; echo; echo \"$marker \$__s\"\n")
            w.flush()
            val f = reader.submit(
                Callable<Pair<String, Int>?> {
                    val sb = StringBuilder()
                    var res: Pair<String, Int>? = null
                    while (true) {
                        val line = r.readLine() ?: break
                        if (line.startsWith("$marker ")) {
                            res = sb.toString().trimEnd('\n') to (line.substringAfter(' ').trim().toIntOrNull() ?: -1)
                            break
                        }
                        sb.append(line).append('\n')
                    }
                    res
                },
            )
            val res = try {
                f.get(timeoutMs, TimeUnit.MILLISECONDS)
            } catch (e: TimeoutException) {
                Log.w(TAG, "shell command timed out: $cmd")
                close()
                f.cancel(true)
                return null
            }
            when {
                res == null -> {
                    close()
                    null
                }
                res.second != 0 -> {
                    Log.w(TAG, "shell command failed (${res.second}): $cmd: ${res.first}")
                    null
                }
                else -> res.first
            }
        } catch (e: ExecutionException) {
            Log.w(TAG, "shell read failed: ${e.cause?.message}")
            close()
            null
        } catch (e: Exception) {
            Log.w(TAG, "shell command failed: ${e.message}")
            close()
            null
        }
    }

    @Synchronized
    fun close() {
        try {
            out?.write("exit\n")
            out?.flush()
        } catch (_: Exception) {
        }
        try {
            shell?.waitFor(300, TimeUnit.MILLISECONDS)
        } catch (_: Exception) {
        }
        // Also ends a read blocked in the reader thread.
        shell?.destroy()
        shell = null
        out = null
        inp = null
    }

    /** Whether root is usable (may block for seconds). */
    fun hasRoot(): Boolean = ensureShell()

    // ---------------------------------------------------------------- access ---

    /** Whether this channel exists on the device. */
    @Synchronized
    fun exists(ch: Channel): Boolean {
        if (!ensureShell()) return false
        return run("[ -w ${ch.dir}/brightness ]") != null
    }

    /** `max_brightness` of a channel (cached; 255 if it cannot be read). */
    @Synchronized
    fun maxBrightness(ch: Channel): Int {
        maxCache[ch.node]?.let { return it }
        if (!ensureShell()) return 255
        val v = run("cat ${ch.dir}/max_brightness")?.trim()?.toIntOrNull() ?: return 255
        val clamped = v.coerceIn(1, 255)
        maxCache[ch.node] = clamped
        return clamped
    }

    @Synchronized
    fun brightness(ch: Channel): Int? {
        if (!ensureShell()) return null
        return run("cat ${ch.dir}/brightness")?.trim()?.toIntOrNull()
    }

    /** Sets one channel, clamped to its own maximum. */
    @Synchronized
    fun set(ch: Channel, value: Int): Boolean {
        if (!ensureShell()) return false
        val v = value.coerceIn(0, maxBrightness(ch))
        val ok = run("echo $v > ${ch.dir}/brightness") != null
        if (ok) generation.merge(ch.zone, 1L) { x, y -> x + y }
        return ok
    }

    /**
     * Sets a zone from 0-255 per colour, scaled to each channel's maximum, in one round-trip so the colours change
     * together (`&&`: any failed write fails the call). Returns the zone's new generation, or null on failure.
     */
    @Synchronized
    fun setZoneTracked(zone: Zone, r: Int, g: Int, b: Int): Long? {
        if (!ensureShell()) return null
        val cmd = Color.entries.joinToString(" && ") { c ->
            val ch = Channel(zone, c)
            val raw = when (c) {
                Color.RED -> r
                Color.GREEN -> g
                Color.BLUE -> b
            }
            val v = (raw.coerceIn(0, 255) * maxBrightness(ch) / 255)
            "echo $v > ${ch.dir}/brightness"
        }
        if (run(cmd) == null) return null
        return generation.merge(zone, 1L) { x, y -> x + y }
    }

    fun setZone(zone: Zone, r: Int, g: Int, b: Int): Boolean = setZoneTracked(zone, r, g, b) != null

    /** Switches a zone off unless something was written to it after generation `gen`. */
    @Synchronized
    fun offIfUnchanged(zone: Zone, gen: Long) {
        if ((generation[zone] ?: 0L) == gen) setZone(zone, 0, 0, 0)
    }

    fun off(zone: Zone): Boolean = setZone(zone, 0, 0, 0)

    fun offAll(): Boolean = Zone.entries.all { off(it) }

    /** Current state of every existing channel, for the UI and for /status. */
    @Synchronized
    fun snapshot(): Map<String, Int> {
        if (!ensureShell()) return emptyMap()
        val m = LinkedHashMap<String, Int>()
        for (ch in channels) {
            brightness(ch)?.let { m[ch.node] = it }
        }
        return m
    }
}
