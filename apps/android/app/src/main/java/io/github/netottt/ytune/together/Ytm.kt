package io.github.netottt.ytune.together

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings

/** The official YouTube Music app: open songs in it, read and drive its player. */
object Ytm {
    const val PACKAGE = "com.google.android.apps.youtube.music"

    data class Now(val title: String, val artist: String, val posMs: Long, val durMs: Long, val playing: Boolean)

    fun hasAccess(ctx: Context): Boolean {
        val flat = Settings.Secure.getString(ctx.contentResolver, "enabled_notification_listeners") ?: return false
        val me = ComponentName(ctx, PlayerAccess::class.java)
        return flat.split(':').any { ComponentName.unflattenFromString(it) == me }
    }

    fun openAccessSettings(ctx: Context) {
        ctx.startActivity(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    fun installed(ctx: Context): Boolean =
        runCatching { ctx.packageManager.getPackageInfo(PACKAGE, 0) }.isSuccess

    /** Plays a song in YouTube Music (replaces what it was playing). */
    fun play(ctx: Context, videoId: String) {
        val i = Intent(Intent.ACTION_VIEW, Uri.parse("https://music.youtube.com/watch?v=$videoId"))
            .setPackage(PACKAGE)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        ctx.startActivity(i)
        // YouTube Music comes to the front to load the song; once it has, move our task back on top
        // (a plain startActivity only reaches our task's top, it does not raise the task)
        val act = ctx as? android.app.Activity ?: return
        val task = act.taskId
        Handler(Looper.getMainLooper()).postDelayed({
            ctx.getSystemService(android.app.ActivityManager::class.java)?.moveTaskToFront(task, 0)
        }, 1500)
    }

    /** YouTube Music's player, when it has one and we have notification access. */
    fun controller(ctx: Context): MediaController? {
        if (!hasAccess(ctx)) return null
        val msm = ctx.getSystemService(MediaSessionManager::class.java) ?: return null
        val sessions = runCatching { msm.getActiveSessions(ComponentName(ctx, PlayerAccess::class.java)) }.getOrNull() ?: return null
        return sessions.firstOrNull { it.packageName == PACKAGE }
    }

    fun now(c: MediaController): Now? {
        val m = c.metadata ?: return null
        val s = c.playbackState
        val playing = s?.state == PlaybackState.STATE_PLAYING
        // the position Android reports is from its last update: move it on by the time since then
        var pos = s?.position ?: 0L
        if (s != null && playing) {
            pos += ((SystemClock.elapsedRealtime() - s.lastPositionUpdateTime) * s.playbackSpeed).toLong()
        }
        return Now(
            title = m.getString(MediaMetadata.METADATA_KEY_TITLE) ?: "",
            artist = m.getString(MediaMetadata.METADATA_KEY_ARTIST) ?: "",
            posMs = pos,
            durMs = m.getLong(MediaMetadata.METADATA_KEY_DURATION),
            playing = playing,
        )
    }
}
