package kr.npcfw.led

import android.app.Activity
import android.os.Bundle
import android.view.View
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.SeekBar
import android.widget.Spinner
import android.widget.TextView
import android.widget.Toast
import androidx.core.content.edit
import java.security.SecureRandom

/**
 * The whole UI: pick a zone, set a colour with three sliders, and switch the webhook on or off.
 *
 * Kept to plain views on purpose — this runs on a payment terminal's modest hardware, and the screen is small.
 */
class MainActivity : Activity() {
    private lateinit var zoneSpinner: Spinner
    private lateinit var bars: List<SeekBar>
    private lateinit var status: TextView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.main)

        zoneSpinner = findViewById(R.id.zone)
        val zoneNames = listOf(getString(R.string.zone_all)) + Led.Zone.entries.map {
            when (it) {
                Led.Zone.FRONT -> getString(R.string.zone_front)
                Led.Zone.IC -> getString(R.string.zone_ic)
                Led.Zone.MSR -> getString(R.string.zone_msr)
            }
        }
        zoneSpinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, zoneNames)

        bars = listOf(findViewById(R.id.red), findViewById(R.id.green), findViewById(R.id.blue))
        bars.forEach { bar ->
            bar.max = 255
            bar.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(sb: SeekBar?, p: Int, fromUser: Boolean) {
                    if (fromUser) applyColor()
                }

                override fun onStartTrackingTouch(sb: SeekBar?) {}
                override fun onStopTrackingTouch(sb: SeekBar?) {}
            })
        }

        findViewById<Button>(R.id.off).setOnClickListener {
            bars.forEach { it.progress = 0 }
            applyColor()
        }
        findViewById<Button>(R.id.test).setOnClickListener { runTest() }

        val prefs = LedService.prefs(this)
        val webhook = findViewById<CheckBox>(R.id.webhook)
        val portField = findViewById<EditText>(R.id.port)
        val tokenField = findViewById<EditText>(R.id.token)
        val restore = findViewById<CheckBox>(R.id.restore)

        portField.setText(prefs.getInt(LedService.KEY_PORT, LedService.DEFAULT_PORT).toString())
        if (prefs.getString(LedService.KEY_TOKEN, "").isNullOrEmpty()) {
            prefs.edit { putString(LedService.KEY_TOKEN, newToken()) }
        }
        tokenField.setText(prefs.getString(LedService.KEY_TOKEN, ""))
        webhook.isChecked = prefs.getBoolean(LedService.KEY_WEBHOOK, false)
        restore.isChecked = prefs.getBoolean(BootReceiver.KEY_RESTORE, false)

        webhook.setOnCheckedChangeListener { _, on ->
            val port = portField.text.toString().toIntOrNull()
            val token = tokenField.text.toString().trim()
            if (on && (port == null || port !in 1024..65535)) {
                webhook.isChecked = false
                toast(getString(R.string.err_port))
                return@setOnCheckedChangeListener
            }
            if (on && token.length < 8) {
                webhook.isChecked = false
                toast(getString(R.string.err_token))
                return@setOnCheckedChangeListener
            }
            prefs.edit {
                putBoolean(LedService.KEY_WEBHOOK, on)
                if (port != null) putInt(LedService.KEY_PORT, port)
                putString(LedService.KEY_TOKEN, token)
            }
            LedService.sync(this)
            showStatus()
        }
        restore.setOnCheckedChangeListener { _, on -> prefs.edit { putBoolean(BootReceiver.KEY_RESTORE, on) } }

        status = findViewById(R.id.status)
        showStatus()
    }

    private fun zones(): List<Led.Zone> =
        if (zoneSpinner.selectedItemPosition == 0) Led.Zone.entries.toList() else listOf(Led.Zone.entries[zoneSpinner.selectedItemPosition - 1])

    private fun applyColor() {
        val (r, g, b) = Triple(bars[0].progress, bars[1].progress, bars[2].progress)
        if (!Led.hasRoot()) {
            toast(getString(R.string.err_no_root))
            return
        }
        val ok = zones().all { Led.setZone(it, r, g, b) }
        if (!ok) toast(getString(R.string.err_write))
        LedService.prefs(this).edit {
            putInt("last_r", r)
            putInt("last_g", g)
            putInt("last_b", b)
        }
    }

    /** Lights each colour of each zone briefly, then leaves everything off. */
    private fun runTest() {
        if (!Led.hasRoot()) {
            toast(getString(R.string.err_no_root))
            return
        }
        Thread {
            for (zone in Led.Zone.entries) {
                for (c in Led.Color.entries) {
                    val r = if (c == Led.Color.RED) 255 else 0
                    val g = if (c == Led.Color.GREEN) 255 else 0
                    val b = if (c == Led.Color.BLUE) 255 else 0
                    Led.setZone(zone, r, g, b)
                    Thread.sleep(400)
                }
                Led.off(zone)
            }
            runOnUiThread { showStatus() }
        }.apply { isDaemon = true }.start()
    }

    private fun showStatus() {
        val sb = StringBuilder()
        sb.append(getString(if (Led.hasRoot()) R.string.root_ok else R.string.root_no)).append('\n')
        val snap = Led.snapshot()
        if (snap.isEmpty()) {
            sb.append(getString(R.string.no_channels))
        } else {
            sb.append(snap.entries.joinToString("  ") { "${it.key}=${it.value}" })
        }
        val prefs = LedService.prefs(this)
        if (prefs.getBoolean(LedService.KEY_WEBHOOK, false)) {
            val port = prefs.getInt(LedService.KEY_PORT, LedService.DEFAULT_PORT)
            val addrs = WebhookServer.localAddresses()
            sb.append('\n').append(getString(R.string.webhook_on, addrs.firstOrNull() ?: "?", port))
        }
        status.text = sb.toString()
        findViewById<View>(R.id.status).visibility = View.VISIBLE
    }

    private fun newToken(): String {
        val bytes = ByteArray(12)
        SecureRandom().nextBytes(bytes)
        return bytes.joinToString("") { "%02x".format(it) }
    }

    private fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_SHORT).show()

    override fun onResume() {
        super.onResume()
        if (::status.isInitialized) showStatus()
    }
}
