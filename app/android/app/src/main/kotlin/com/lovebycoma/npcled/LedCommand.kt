package com.lovebycoma.npcled

import java.util.concurrent.TimeUnit

/**
 * One LED request, however it arrived (UI, Tasker broadcast, webhook). Parsing lives here so all three paths
 * behave identically and are testable without Android.
 */
data class LedCommand(
    val zones: List<Led.Zone>,
    val r: Int,
    val g: Int,
    val b: Int,
    /** Switch off after this many milliseconds; 0 = stay on. */
    val durationMs: Long = 0,
) {
    companion object {
        /** One day; longer timers are almost certainly a unit mistake. */
        const val MAX_DURATION_MS = 24L * 60 * 60 * 1000

        /** Named colours accepted by `color=`; anything else must use r/g/b or a hex value. */
        private val NAMES = mapOf(
            "off" to Triple(0, 0, 0),
            "red" to Triple(255, 0, 0),
            "green" to Triple(0, 255, 0),
            "blue" to Triple(0, 0, 255),
            "yellow" to Triple(255, 255, 0),
            "cyan" to Triple(0, 255, 255),
            "magenta" to Triple(255, 0, 255),
            "white" to Triple(255, 255, 255),
        )

        /**
         * Builds a command from string parameters (extras or query values; all optional):
         * `zone` = front|ic|msr|all (default all), `color` = name or #rrggbb, `r`/`g`/`b` = 0-255,
         * `brightness` = 0-255 scales the colour, `duration` = milliseconds.
         * Returns null with a reason when a value is unusable, so callers can report it.
         */
        fun parse(get: (String) -> String?): Result<LedCommand> {
            val zoneArg = get("zone")?.trim()?.lowercase() ?: "all"
            val zones = if (zoneArg == "all" || zoneArg.isEmpty()) {
                Led.Zone.entries.toList()
            } else {
                val found = zoneArg.split(',').map { it.trim() }.map { Led.Zone.of(it) ?: return Result.failure(IllegalArgumentException("unknown zone: $it")) }
                found
            }

            var rgb: Triple<Int, Int, Int>? = null
            get("color")?.trim()?.lowercase()?.let { c ->
                rgb = NAMES[c] ?: parseHex(c) ?: return Result.failure(IllegalArgumentException("unknown color: $c"))
            }
            val rr = get("r")?.toIntOrNull()
            val gg = get("g")?.toIntOrNull()
            val bb = get("b")?.toIntOrNull()
            if (rr != null || gg != null || bb != null) {
                val base = rgb ?: Triple(0, 0, 0)
                rgb = Triple(rr ?: base.first, gg ?: base.second, bb ?: base.third)
            }
            var (r, g, b) = rgb ?: return Result.failure(IllegalArgumentException("no color given (use color=, or r=/g=/b=)"))

            get("brightness")?.toIntOrNull()?.let { br ->
                val s = br.coerceIn(0, 255)
                r = r * s / 255
                g = g * s / 255
                b = b * s / 255
            }
            val dur = get("duration")?.toLongOrNull() ?: 0L
            if (dur !in 0..MAX_DURATION_MS) return Result.failure(IllegalArgumentException("duration must be 0..$MAX_DURATION_MS ms"))
            return Result.success(LedCommand(zones, r.coerceIn(0, 255), g.coerceIn(0, 255), b.coerceIn(0, 255), dur))
        }

        private fun parseHex(s: String): Triple<Int, Int, Int>? {
            val h = s.removePrefix("#").removePrefix("0x")
            if (h.length != 6 || h.any { it.digitToIntOrNull(16) == null }) return null
            return Triple(h.substring(0, 2).toInt(16), h.substring(2, 4).toInt(16), h.substring(4, 6).toInt(16))
        }
    }

    /** Applies the command; true when every zone was written. Blocking: call off the main thread. */
    fun apply(): Boolean {
        var ok = true
        for (z in zones) {
            val gen = Led.setZoneTracked(z, r, g, b)
            if (gen == null) {
                ok = false
                continue
            }
            // Off later, unless a newer request wrote this zone in the meantime.
            if (durationMs > 0) Led.timers.schedule({ Led.offIfUnchanged(z, gen) }, durationMs, TimeUnit.MILLISECONDS)
        }
        return ok
    }

    override fun toString(): String = "zones=${zones.joinToString(",") { it.id }} rgb=$r,$g,$b duration=$durationMs"
}
