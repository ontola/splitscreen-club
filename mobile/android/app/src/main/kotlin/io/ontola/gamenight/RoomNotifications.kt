package io.ontola.gamenight

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/// "You're in room X" notifications only mean something while the player is
/// in that room. The cloud tags them `room-<code>` (push.rs) and sends a
/// silent `room_gone` message once the player is out of that room (it closed,
/// they left, or were dropped); this receiver takes the notification away,
/// also while the app is not running. Opening the app clears any that are
/// left ([clear]).
class RoomNotifications : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.getStringExtra("kind") != "room_gone") return
        val room = intent.getStringExtra("closed_room") ?: return
        if (!Regex("^[A-Z0-9]{6}$").matches(room)) return
        manager(context).cancel("room-$room", 0)
    }

    companion object {
        private fun manager(context: Context) =
            context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        /// Removes every room notification. Also the untagged ones from
        /// before tags ("FCM-Notification:..."), which could be stale bug
        /// reports too; bug reports from now on are tagged `bug-<code>`.
        fun clear(context: Context) {
            val manager = manager(context)
            for (shown in manager.activeNotifications) {
                val tag = shown.tag ?: continue
                if (tag.startsWith("room-") || tag.startsWith("FCM-Notification")) {
                    manager.cancel(tag, shown.id)
                }
            }
        }
    }
}
