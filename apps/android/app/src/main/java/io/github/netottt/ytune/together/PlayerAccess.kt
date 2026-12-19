package io.github.netottt.ytune.together

import android.service.notification.NotificationListenerService

/**
 * Only declared so the user can grant notification access: with it, Android lists the other apps'
 * media sessions (MediaSessionManager.getActiveSessions), which is how we read and control YouTube
 * Music. No notification is read.
 */
class PlayerAccess : NotificationListenerService()
