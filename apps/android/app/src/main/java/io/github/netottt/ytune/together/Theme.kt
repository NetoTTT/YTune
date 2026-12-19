package io.github.netottt.ytune.together

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily

/**
 * The YTune Lite palette (night surfaces, paper cards, ink outlines, flat accents), built by the
 * desktop's own Rust code: the Noite preset, or "follow the cover" from the playing song's cover.
 */
data class Pal(
    val a1: Color, val a2: Color, val a3: Color,
    val bg: Color, val panel: Color, val panel2: Color,
    val paper: Color, val paper2: Color, val ink: Color, val inkmute: Color,
    val text: Color, val muted: Color, val onacc: Color, val edge: Color,
) {
    companion object {
        /** From Rust's ARGB list: a1, a2, a3, bg, panel, panel2, paper, paper2, ink, inkmute, text, muted, onacc, edge. */
        fun of(argb: List<Int>): Pal {
            val c = argb.map { Color(it) }
            return Pal(c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7], c[8], c[9], c[10], c[11], c[12], c[13])
        }

        val default: Pal by lazy { of(uniffi.ytune_mobile.defaultPalette()) }
    }
}

/** The palette, each colour easing to its new value (like the Lite's theme change). */
@Composable
private fun eased(c: Color): Color {
    val v by animateColorAsState(c, tween(700), label = "pal")
    return v
}

@Composable
fun animated(p: Pal): Pal = Pal(
    eased(p.a1), eased(p.a2), eased(p.a3), eased(p.bg), eased(p.panel), eased(p.panel2), eased(p.paper), eased(p.paper2),
    eased(p.ink), eased(p.inkmute), eased(p.text), eased(p.muted), eased(p.onacc), eased(p.edge),
)

/** The Lite's brush lettering (titles) and its icon font (Segoe Fluent codepoints). */
val Brush = FontFamily(Font(R.font.ytune_brush))
val Icons = FontFamily(Font(R.font.ytune_icons))

object Glyph {
    const val PLAY = ""
    const val PAUSE = ""
    const val PREV = ""
    const val NEXT = ""
    const val NOTE = ""
    const val PERSON = ""
    const val HEART = "\uEB52"
    const val DESKTOP = ""
    const val TERMINAL = ""
    const val PHONE = ""

    /** The icon of the YTune a room member runs (relay v6 `app`), "" when unknown. */
    fun app(a: String) = when (a) { "lite" -> DESKTOP; "tui" -> TERMINAL; "android" -> PHONE; else -> "" }

    const val CHECK = ""
}
