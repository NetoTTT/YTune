package io.github.netottt.ytune.together

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import org.json.JSONObject
import uniffi.ytune_mobile.HostTrack
import uniffi.ytune_mobile.Room
import uniffi.ytune_mobile.RoomListener
import uniffi.ytune_mobile.RoomView
import uniffi.ytune_mobile.Step
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Executors

/**
 * The app's state: the room (Rust), following the host on YouTube Music, covers and the palette.
 * Compose reads the `by mutableStateOf` fields; everything runs on the main thread except downloads.
 */
class Together(private val act: Activity) {
    private val ui = Handler(Looper.getMainLooper())
    private val prefs = act.getSharedPreferences("together", Context.MODE_PRIVATE)

    var relay by mutableStateOf<String?>(null); private set
    var access by mutableStateOf(false); private set
    var installed by mutableStateOf(true); private set
    var inRoom by mutableStateOf(false); private set
    var code by mutableStateOf(prefs.getString("code", "") ?: "")
    var name by mutableStateOf(prefs.getString("name", android.os.Build.MODEL) ?: "")
    var status by mutableStateOf(""); private set
    var view by mutableStateOf<RoomView?>(null); private set
    var host by mutableStateOf<HostTrack?>(null); private set
    var pal by mutableStateOf(Pal.default); private set

    private var room: Room? = null
    // what we last told YouTube Music to play, and how long to let it load before judging it
    private var want = ""
    private var holdUntil = 0L

    // ---- covers: downloaded and cropped by Rust (the desktop's code), with their palette ----
    private val covers = mutableStateMapOf<String, ImageBitmap>()
    private val palettes = HashMap<String, List<Int>>()
    private val loading = HashSet<String>()
    private val pool = Executors.newFixedThreadPool(3)

    /** The cover at `px` pixels when it is here; starts downloading it otherwise. */
    fun cover(url: String, px: Int): ImageBitmap? {
        if (url.isEmpty()) return null
        val key = "$px|$url"
        covers[key]?.let { return it }
        if (loading.add(key)) pool.execute {
            val c = runCatching { uniffi.ytune_mobile.fetchCover(url, px.toUInt()) }.getOrNull()
            val bmp = c?.let {
                val side = it.side.toInt()
                Bitmap.createBitmap(it.argb.toIntArray(), side, side, Bitmap.Config.ARGB_8888).asImageBitmap()
            }
            ui.post {
                if (bmp != null) {
                    covers[key] = bmp
                    palettes[url] = c.palette
                    if (url == host?.thumb) pal = Pal.of(c.palette)
                } else {
                    loading.remove(key) // try again later
                }
            }
        }
        return null
    }

    // ---- relay address and the room ----

    fun start() {
        Thread {
            val addr = runCatching {
                val conn = URL(uniffi.ytune_mobile.relayIndexUrl()).openConnection() as HttpURLConnection
                conn.connectTimeout = 8000; conn.readTimeout = 8000
                uniffi.ytune_mobile.relayFromIndex(conn.inputStream.bufferedReader().readText())
            }.getOrNull()
            ui.post { relay = addr ?: uniffi.ytune_mobile.relayFromIndex("") }
        }.start()
        ui.post(tick)
    }

    fun stop() {
        leave(null)
        ui.removeCallbacks(tick)
        pool.shutdownNow()
    }

    fun join() {
        val addr = relay ?: run { status = "Ainda buscando o endereço do relay…"; return }
        if (!access) { status = "Ative o acesso ao player primeiro"; return }
        leave(null)
        val listener = object : RoomListener {
            override fun onEvent(json: String) {
                val e = JSONObject(json)
                ui.post { onEvent(e) }
            }
        }
        room = runCatching { Room.join(addr, code, name, listener) }.getOrElse {
            status = "Código inválido: são 6 letras e números"; return
        }
        prefs.edit().putString("code", code.uppercase()).putString("name", name).apply()
        want = ""
        inRoom = true
        status = "Conectando…"
    }

    fun leave(why: String?) {
        room?.leave(); room?.destroy(); room = null
        inRoom = false; view = null; host = null; pal = Pal.default
        if (why != null) status = why
    }

    private fun onEvent(e: JSONObject) {
        when (e.getString("e")) {
            "up" -> status = ""
            "down" -> status = "Conexão caiu, tentando de novo em ${e.optInt("retry_in")} s"
            "ended" -> leave(when (e.optString("why")) {
                "no such room" -> "Essa sala não existe (o anfitrião precisa estar nela)"
                "room is full" -> "A sala está cheia"
                else -> "A sala acabou"
            })
        }
        refresh()
    }

    private fun refresh() {
        val r = room ?: return
        view = r.view()
        val h = r.host()
        if (h?.thumb != host?.thumb) {
            pal = h?.thumb?.let { palettes[it] }?.let { Pal.of(it) } ?: pal
        }
        host = h
    }

    // ---- DJ ----

    fun control(op: String) { room?.control(op) }
    fun seekBy(s: Double) { val h = host ?: return; room?.seek((h.pos + s).coerceIn(0.0, if (h.dur > 0) h.dur else Double.MAX_VALUE)) }
    fun jump(vid: String, id: String) { room?.jump(vid, id) }

    fun openAccess() = Ytm.openAccessSettings(act)

    /** Once a second: permissions, the room's state, and one step to follow the host. */
    private val tick = object : Runnable {
        override fun run() {
            installed = Ytm.installed(act)
            access = Ytm.hasAccess(act)
            refresh()
            room?.let { r ->
                val c = Ytm.controller(act)
                val n = c?.let { Ytm.now(it) }
                if (SystemClock.elapsedRealtime() >= holdUntil) {
                    when (val s = r.step(want, (n?.posMs ?: 0L) / 1000.0, n?.playing == true, false)) {
                        is Step.Load -> {
                            Ytm.play(act, s.vid)
                            want = s.vid
                            holdUntil = SystemClock.elapsedRealtime() + 4000
                        }
                        is Step.Seek -> c?.transportControls?.seekTo((s.pos * 1000).toLong())
                        is Step.Play -> c?.transportControls?.play()
                        is Step.Pause -> c?.transportControls?.pause()
                        else -> {}
                    }
                }
            }
            ui.postDelayed(this, 1000)
        }
    }
}
