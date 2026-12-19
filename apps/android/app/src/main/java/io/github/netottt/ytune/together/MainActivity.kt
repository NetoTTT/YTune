package io.github.netottt.ytune.together

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material3.Text
import uniffi.ytune_mobile.Track

/** YTune Together: join a room as a listener (or DJ) and follow it on the official YouTube Music app. */
class MainActivity : ComponentActivity() {
    private lateinit var t: Together

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        t = Together(this)
        t.start()
        setContent { Screen(t) }
    }

    override fun onDestroy() { t.stop(); super.onDestroy() }
}

private val P = staticCompositionLocalOf { Pal.default }

private val card = RoundedCornerShape(16.dp)

@Composable
private fun Screen(t: Together) {
    val p = animated(t.pal)
    CompositionLocalProvider(P provides p) {
        LazyColumn(
            Modifier.fillMaxSize().background(p.bg).systemBarsPadding(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item { Header(t) }
            if (!t.installed) item { Notice("O YouTube Music não está instalado neste celular.") }
            else if (!t.access) item {
                Paper {
                    Label("Acesso ao player")
                    Body("Para tocar junto, o YTune Together precisa ver e controlar o player do YouTube Music. Ative \"YTune Together\" na lista que vai abrir.")
                    Spacer(Modifier.height(12.dp))
                    Pill("Abrir configuração", onClick = t::openAccess)
                }
            }
            if (!t.inRoom) item { Join(t) }
            else {
                item { Now(t) }
                val v = t.view
                if (v != null && v.members.isNotEmpty()) item { Members(t) }
                if (v != null) {
                    val list = if (v.mode == "requests") v.queue else v.upcoming
                    if (list.isNotEmpty()) {
                        item { Heading(if (v.mode == "requests") "Fila da sala" else "Fila do anfitrião") }
                        itemsIndexed(list, key = { i, x -> "$i${x.vid}" }) { i, x ->
                            TrackRow(t, x, playing = v.mode != "requests" && i == v.cur, dj = v.dj)
                        }
                    }
                }
                item { Spacer(Modifier.height(8.dp)); Pill("Sair da sala", ghost = true) { t.leave("Você saiu da sala") } }
            }
        }
    }
}

// ---- pieces in the Lite's style: paper cards with a thick ink edge on the night background ----

@Composable
private fun Paper(pad: Dp = 16.dp, content: @Composable ColumnScope.() -> Unit) {
    val p = P.current
    Column(
        Modifier.fillMaxWidth().clip(card).background(p.paper).border(BorderStroke(2.5.dp, p.edge), card).padding(pad),
        content = content,
    )
}

@Composable
private fun T(s: String, size: TextUnit, color: Color, weight: FontWeight = FontWeight.Normal, lines: Int = Int.MAX_VALUE, font: androidx.compose.ui.text.font.FontFamily? = null) =
    Text(s, color = color, fontSize = size, fontWeight = weight, maxLines = lines, overflow = TextOverflow.Ellipsis, fontFamily = font)

@Composable private fun Label(s: String) = T(s, 18.sp, P.current.ink, FontWeight.Bold)
@Composable private fun Body(s: String) = T(s, 14.sp, P.current.inkmute)
@Composable private fun Heading(s: String) = T(s, 26.sp, P.current.text, font = Brush)

@Composable
private fun Notice(s: String) {
    val p = P.current
    Box(Modifier.fillMaxWidth().clip(card).background(p.panel2).padding(14.dp)) { T(s, 14.sp, p.text) }
}

@Composable
private fun Pill(label: String, ghost: Boolean = false, icon: Boolean = false, size: Dp = 0.dp, onClick: () -> Unit) {
    val p = P.current
    val shape = if (size > 0.dp) CircleShape else RoundedCornerShape(50)
    var m = Modifier.clip(shape).background(if (ghost) Color.Transparent else p.a1)
        .border(BorderStroke(2.5.dp, if (ghost) p.muted else p.edge), shape)
        .clickable(onClick = onClick)
    m = if (size > 0.dp) m.size(size) else m.padding(horizontal = 18.dp, vertical = 10.dp)
    Box(m, contentAlignment = Alignment.Center) {
        T(label, if (icon) 22.sp else 15.sp, if (ghost) p.text else p.onacc, FontWeight.SemiBold, font = if (icon) Icons else null)
    }
}

@Composable
private fun Header(t: Together) {
    val p = P.current
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(top = 4.dp)) {
        T("YTune", 40.sp, p.a2, font = Brush)
        Spacer(Modifier.width(8.dp))
        T("Together", 20.sp, p.muted, FontWeight.Medium)
    }
    if (t.status.isNotEmpty()) { Spacer(Modifier.height(6.dp)); T(t.status, 14.sp, p.a2) }
}

@Composable
private fun Field(value: String, hint: String, caps: Boolean, onChange: (String) -> Unit) {
    val p = P.current
    val shape = RoundedCornerShape(12.dp)
    Box(Modifier.fillMaxWidth().clip(shape).background(p.paper2).border(BorderStroke(2.dp, p.edge), shape).padding(12.dp)) {
        if (value.isEmpty()) T(hint, 16.sp, p.inkmute)
        BasicTextField(
            value, onChange, singleLine = true,
            textStyle = TextStyle(color = p.ink, fontSize = 16.sp, fontWeight = if (caps) FontWeight.Bold else FontWeight.Normal, letterSpacing = if (caps) 3.sp else 0.sp),
            cursorBrush = SolidColor(p.a1),
            keyboardOptions = KeyboardOptions(capitalization = if (caps) KeyboardCapitalization.Characters else KeyboardCapitalization.Words),
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun Join(t: Together) {
    Paper {
        Label("Entrar numa sala")
        Body("Peça o código para quem criou a sala no YTune do computador.")
        Spacer(Modifier.height(12.dp))
        Field(t.code, "Código (6 letras)", caps = true) { t.code = it.uppercase().filter(Char::isLetterOrDigit).take(6) }
        Spacer(Modifier.height(8.dp))
        Field(t.name, "Seu nome na sala", caps = false) { t.name = it.take(32) }
        Spacer(Modifier.height(14.dp))
        Pill("Entrar", onClick = t::join)
    }
}

@Composable
private fun Cover(t: Together, url: String, px: Int, size: Dp, round: Dp) {
    val p = P.current
    val img = t.cover(url, px)
    val shape = RoundedCornerShape(round)
    Box(Modifier.size(size).clip(shape).background(p.panel2).border(BorderStroke(2.dp, p.edge), shape), contentAlignment = Alignment.Center) {
        if (img != null) Image(img, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else T(Glyph.NOTE, (size.value / 3).sp, p.muted, font = Icons)
    }
}

private fun fmt(s: Double): String { val n = s.toLong().coerceAtLeast(0); return "%d:%02d".format(n / 60, n % 60) }

@Composable
private fun Now(t: Together) {
    val p = P.current
    val h = t.host
    val v = t.view
    Paper(pad = 18.dp) {
        if (h == null) {
            Label(if (v?.connected == true) "Na sala" else "Conectando…")
            Body("O anfitrião ainda não está tocando nada.")
            return@Paper
        }
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { Cover(t, h.thumb, 600, 260.dp, 18.dp) }
        Spacer(Modifier.height(16.dp))
        T(h.title, 21.sp, p.ink, FontWeight.Bold, lines = 2)
        T(h.artist, 15.sp, p.inkmute, lines = 1)
        Spacer(Modifier.height(12.dp))
        val frac = if (h.dur > 0) (h.pos / h.dur).toFloat().coerceIn(0f, 1f) else 0f
        Box(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(50)).background(p.paper2).border(BorderStroke(1.5.dp, p.edge), RoundedCornerShape(50))) {
            Box(Modifier.fillMaxWidth(frac).fillMaxHeight().background(p.a1))
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp)) {
            T(fmt(h.pos), 12.sp, p.inkmute); Spacer(Modifier.weight(1f)); T(if (h.dur > 0) fmt(h.dur) else "", 12.sp, p.inkmute)
        }
        Spacer(Modifier.height(10.dp))
        if (v?.dj == true) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly, verticalAlignment = Alignment.CenterVertically) {
                Pill(Glyph.PREV, icon = true, size = 48.dp) { t.control("prev") }
                Pill("−10", size = 48.dp) { t.seekBy(-10.0) }
                Pill(if (h.playing) Glyph.PAUSE else Glyph.PLAY, icon = true, size = 64.dp) { t.control(if (h.playing) "pause" else "play") }
                Pill("+10", size = 48.dp) { t.seekBy(10.0) }
                Pill(Glyph.NEXT, icon = true, size = 48.dp) { t.control("next") }
            }
            Spacer(Modifier.height(8.dp))
            T("Você é DJ: os controles mandam no player do anfitrião", 12.sp, p.inkmute)
        } else {
            val hostName = v?.members?.firstOrNull { it.host }?.name ?: "o anfitrião"
            T("${if (h.playing) "Tocando" else "Pausado"} · ouvindo junto com $hostName", 13.sp, p.inkmute)
        }
    }
}

@Composable
private fun Members(t: Together) {
    val p = P.current
    val v = t.view ?: return
    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        items(v.members, key = { it.id }) { m ->
            val bg = when { m.host -> p.a1; m.dj -> p.a3; else -> p.panel2 }
            val fg = if (m.host || m.dj) p.onacc else p.text
            Row(
                Modifier.clip(RoundedCornerShape(50)).background(bg).border(BorderStroke(2.dp, p.edge), RoundedCornerShape(50)).padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                T(Glyph.PERSON, 13.sp, fg, font = Icons)
                Spacer(Modifier.width(6.dp))
                val tag = when { m.host -> " · anfitrião"; m.dj -> " · DJ"; else -> "" }
                T(m.name + (if (m.me) " (você)" else "") + tag, 13.sp, fg, FontWeight.Medium, lines = 1)
            }
        }
    }
}

@Composable
private fun TrackRow(t: Together, x: Track, playing: Boolean, dj: Boolean) {
    val p = P.current
    val shape = RoundedCornerShape(14.dp)
    var m = Modifier.fillMaxWidth().clip(shape).background(if (playing) p.paper else p.panel)
    if (playing) m = m.border(BorderStroke(2.5.dp, p.edge), shape)
    if (dj && !playing) m = m.clickable { t.jump(x.vid, x.id) }
    Row(m.padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Cover(t, x.thumb, 120, 52.dp, 10.dp)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            T(x.title, 15.sp, if (playing) p.ink else p.text, FontWeight.SemiBold, lines = 1)
            val sub = listOf(x.artist, if (x.from.isNotEmpty()) "por ${x.from}" else "").filter { it.isNotEmpty() }.joinToString(" · ")
            T(sub, 13.sp, if (playing) p.inkmute else p.muted, lines = 1)
        }
        if (playing) T(Glyph.PLAY, 16.sp, p.a1, font = Icons)
        else if (x.dur > 0) T(fmt(x.dur), 12.sp, p.muted)
    }
}
