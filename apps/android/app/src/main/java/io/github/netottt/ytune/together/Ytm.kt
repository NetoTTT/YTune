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

    /**
     * Plays a song in YouTube Music (replaces what it was playing). With its player already up we
     * ask the player itself (it lists play-from-URI and play-from-media-id), so the app stays in
     * the background; otherwise it has to be opened with a link.
     */
    fun play(ctx: Context, videoId: String) {
        val uri = Uri.parse("https://music.youtube.com/watch?v=$videoId")
        val c = controller(ctx)
        if (c == null) {
            playCold(ctx, uri, videoId)
            return
        }
        send(c, uri, videoId)
    }

    /**
     * YouTube Music's player is not up: wake it through its media browser service (what car
     * screens use), which starts the player without its screen. If it turns us away, open the app.
     */
    private fun playCold(ctx: Context, uri: Uri, videoId: String) {
        val open = { ctx.startActivity(Intent(Intent.ACTION_VIEW, uri).setPackage(PACKAGE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
        var browser: android.media.browse.MediaBrowser? = null
        browser = android.media.browse.MediaBrowser(
            ctx,
            ComponentName(PACKAGE, "$PACKAGE.mediabrowser.MusicBrowserService"),
            object : android.media.browse.MediaBrowser.ConnectionCallback() {
                override fun onConnected() {
                    val b = browser ?: return
                    send(MediaController(ctx, b.sessionToken), uri, videoId)
                    // keep the connection a moment so the player has started before we let go
                    Handler(Looper.getMainLooper()).postDelayed({ b.disconnect() }, 8000)
                }
                // it turns us away (only cars and Google apps get in), but asking already started
                // its process; its player may come up on its own, or with a media button press
                override fun onConnectionFailed() = wake(ctx, uri, videoId, open)
            },
            null,
        )
        runCatching { browser!!.connect() }.onFailure { open() }
    }

    /** Waits for YouTube Music's player (pressing play once, like headphones do); opens the app if it never shows. */
    private fun wake(ctx: Context, uri: Uri, videoId: String, open: () -> Unit) {
        val h = Handler(Looper.getMainLooper())
        var pressed = false
        fun check(tries: Int) {
            val c = controller(ctx)
            when {
                c != null -> send(c, uri, videoId)
                tries == 0 -> open()
                else -> {
                    if (!pressed && tries <= 8) {
                        pressed = true
                        val press = Intent(Intent.ACTION_MEDIA_BUTTON)
                            .setComponent(ComponentName(PACKAGE, "$PACKAGE.mediabrowser.MusicBrowserService"))
                            .putExtra(Intent.EXTRA_KEY_EVENT, android.view.KeyEvent(android.view.KeyEvent.ACTION_DOWN, android.view.KeyEvent.KEYCODE_MEDIA_PLAY))
                        runCatching { ctx.startForegroundService(press) }
                    }
                    h.postDelayed({ check(tries - 1) }, 500)
                }
            }
        }
        check(12)
    }

    private fun send(c: MediaController, uri: Uri, videoId: String) {
        val before = c.metadata?.getString(MediaMetadata.METADATA_KEY_TITLE)
        c.transportControls.playFromUri(uri, null)
        // if the player ignored the URI, try the video id as a media id
        Handler(Looper.getMainLooper()).postDelayed({
            if (c.metadata?.getString(MediaMetadata.METADATA_KEY_TITLE) == before) {
                c.transportControls.playFromMediaId(videoId, null)
            }
        }, 3000)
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
