package kr.npcfw.led

import android.util.Log
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.util.concurrent.TimeUnit

/**
 * The device's indicator LEDs, as Linux LED-class channels under /sys/class/leds.
 *
 * Three zones (front indicator, IC card slot, MSR swipe slot) x three colours. An ordinary app cannot write
 * `brightness` here, so every access goes through one long-lived root shell (the Magisk build pre-grants root to
 * this app). Keeping one shell open matters: starting `su` per write costs tens of milliseconds, which is visible
 * when a colour is animated.
 *
 * Nothing here has been checked on real hardware; channel names come from docs/cleanroom/SPEC.md.
 */
object Led {
    private const val TAG = "npc-led"
    private const val BASE = "/sys/class/leds"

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

    private val maxCache = HashMap<String, Int>()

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
            val who = run("id -u") ?: return false
            if (who.trim() != "0") {
                Log.w(TAG, "shell is not root (uid $who)")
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

    /** Runs one command in the root shell and returns its output, or null on failure. */
    @Synchronized
    private fun run(cmd: String): String? {
        val w = out ?: return null
        val r = inp ?: return null
        return try {
            // A marker line tells us where this command's output ends.
            val marker = "__npc_${System.nanoTime()}__"
            w.write("$cmd\necho $marker\n")
            w.flush()
            val sb = StringBuilder()
            while (true) {
                val line = r.readLine() ?: return null
                if (line == marker) break
                sb.append(line).append('\n')
            }
            sb.toString()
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
        shell?.destroy()
        shell = null
        out = null
        inp = null
    }

    /** Whether root is usable. */
    fun hasRoot(): Boolean = ensureShell()

    // ---------------------------------------------------------------- access ---

    /** Whether this channel exists on the device. */
    fun exists(ch: Channel): Boolean {
        if (!ensureShell()) return false
        return run("[ -w ${ch.dir}/brightness ] && echo y")?.trim() == "y"
    }

    /** `max_brightness` of a channel (cached; 255 if it cannot be read). */
    fun maxBrightness(ch: Channel): Int {
        maxCache[ch.node]?.let { return it }
        if (!ensureShell()) return 255
        val v = run("cat ${ch.dir}/max_brightness")?.trim()?.toIntOrNull() ?: 255
        val clamped = v.coerceIn(1, 255)
        maxCache[ch.node] = clamped
        return clamped
    }

    fun brightness(ch: Channel): Int? {
        if (!ensureShell()) return null
        return run("cat ${ch.dir}/brightness")?.trim()?.toIntOrNull()
    }

    /** Sets one channel, clamped to its own maximum. */
    fun set(ch: Channel, value: Int): Boolean {
        if (!ensureShell()) return false
        val v = value.coerceIn(0, maxBrightness(ch))
        return run("echo $v > ${ch.dir}/brightness") != null
    }

    /**
     * Sets a whole zone from 0-255 per colour, scaled to each channel's maximum.
     * One shell round-trip for all three channels so the colours change together.
     */
    fun setZone(zone: Zone, r: Int, g: Int, b: Int): Boolean {
        if (!ensureShell()) return false
        val cmd = Color.entries.joinToString("; ") { c ->
            val ch = Channel(zone, c)
            val raw = when (c) {
                Color.RED -> r
                Color.GREEN -> g
                Color.BLUE -> b
            }
            val v = (raw.coerceIn(0, 255) * maxBrightness(ch) / 255)
            "echo $v > ${ch.dir}/brightness"
        }
        return run(cmd) != null
    }

    fun off(zone: Zone): Boolean = setZone(zone, 0, 0, 0)

    fun offAll(): Boolean = Zone.entries.all { off(it) }

    /** Current state of every existing channel, for the UI and for /status. */
    fun snapshot(): Map<String, Int> {
        if (!ensureShell()) return emptyMap()
        val m = LinkedHashMap<String, Int>()
        for (ch in channels) {
            brightness(ch)?.let { m[ch.node] = it }
        }
        return m
    }
}
