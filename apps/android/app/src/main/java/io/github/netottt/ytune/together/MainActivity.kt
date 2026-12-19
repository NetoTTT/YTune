package io.github.netottt.ytune.together

import android.app.Activity
import android.graphics.Color
import android.graphics.Typeface
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/**
 * Proof of concept: the Rust bridge answers, YouTube Music plays a song we hand it, and we can read
 * and drive its player (what Listen together needs on a phone, as listener or DJ).
 */
class MainActivity : Activity() {
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var access: TextView
    private lateinit var now: TextView
    private lateinit var relay: TextView

    private val paper = Color.parseColor("#F3EAD4")
    private val ink = Color.parseColor("#1B2621")
    private val muted = Color.parseColor("#B9B39F")
    private val amber = Color.parseColor("#E8B86B")

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val col = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(48, 96, 48, 48)
            setBackgroundColor(Color.parseColor("#23312A"))
        }
        fun text(s: String, size: Float = 15f, color: Int = paper, bold: Boolean = false) = TextView(this).apply {
            text = s; textSize = size; setTextColor(color); if (bold) typeface = Typeface.DEFAULT_BOLD
            setPadding(0, 12, 0, 12)
        }
        fun button(label: String, onClick: () -> Unit) = Button(this).apply {
            text = label; setOnClickListener { onClick() }; isAllCaps = false
        }
        fun row(vararg b: Button) = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            b.forEach { addView(it, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) }
        }

        col.addView(text("YTune Together", 28f, amber, true))
        val bridge = runCatching { "Rust ${uniffi.ytune_mobile.coreVersion()}" }.getOrElse { "Rust: falhou ($it)" }
        col.addView(text("Teste · $bridge", 13f, muted))
        relay = text("Relay: …", 13f, muted)
        col.addView(relay)

        col.addView(text("1. Acesso ao player", 18f, paper, true))
        access = text("")
        col.addView(access)
        col.addView(button("Abrir configuração de acesso às notificações") { Ytm.openAccessSettings(this) })

        col.addView(text("2. Tocar no YouTube Music", 18f, paper, true))
        val link = EditText(this).apply {
            hint = "Link ou ID do vídeo"; setText("dQw4w9WgXcQ"); setTextColor(paper); setHintTextColor(muted)
        }
        col.addView(link)
        col.addView(button("Tocar") {
            val id = uniffi.ytune_mobile.videoId(link.text.toString())
            if (id == null) now.text = "Link inválido" else Ytm.play(this, id)
        })

        col.addView(text("3. Player do YouTube Music", 18f, paper, true))
        now = text("—")
        col.addView(now)
        col.addView(row(
            button("−10 s") { seekBy(-10_000) },
            button("Play/Pause") { Ytm.controller(this)?.let { c -> if (Ytm.now(c)?.playing == true) c.transportControls.pause() else c.transportControls.play() } },
            button("+10 s") { seekBy(10_000) },
        ))
        col.addView(row(button("Ir para 1:00") { Ytm.controller(this)?.transportControls?.seekTo(60_000) }))

        setContentView(ScrollView(this).apply { addView(col, MATCH_PARENT, WRAP_CONTENT) })
        loadRelay()
    }

    private fun seekBy(ms: Long) {
        val c = Ytm.controller(this) ?: return
        val n = Ytm.now(c) ?: return
        c.transportControls.seekTo((n.posMs + ms).coerceIn(0, maxOf(0, n.durMs)))
    }

    private fun loadRelay() = thread {
        val addr = runCatching {
            val conn = URL(uniffi.ytune_mobile.relayIndexUrl()).openConnection() as HttpURLConnection
            conn.connectTimeout = 8000; conn.readTimeout = 8000
            uniffi.ytune_mobile.relayFromIndex(conn.inputStream.bufferedReader().readText())
        }.getOrElse { "erro: ${it.message}" }
        ui.post { relay.text = "Relay: $addr" }
    }

    private val tick = object : Runnable {
        override fun run() {
            access.text = when {
                !Ytm.installed(this@MainActivity) -> "YouTube Music não está instalado"
                Ytm.hasAccess(this@MainActivity) -> "Acesso concedido ✓"
                else -> "Sem acesso: toque no botão abaixo e ative \"YTune Together\""
            }
            val c = Ytm.controller(this@MainActivity)
            val n = c?.let { Ytm.now(it) }
            now.text = when {
                c == null -> "YouTube Music não está tocando (ou sem acesso)"
                n == null -> "Player encontrado, sem música"
                else -> "${n.title}\n${n.artist}\n${fmt(n.posMs)} / ${fmt(n.durMs)} · ${if (n.playing) "tocando" else "pausado"}"
            }
            ui.postDelayed(this, 500)
        }
    }

    private fun fmt(ms: Long): String { val s = ms / 1000; return "%d:%02d".format(s / 60, s % 60) }

    override fun onResume() { super.onResume(); ui.post(tick) }
    override fun onPause() { super.onPause(); ui.removeCallbacks(tick) }
}
