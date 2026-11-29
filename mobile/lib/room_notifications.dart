import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// "You're in room X" notifications are only a nudge to open the app; once
/// it is open the Room tab says where the player is. So opening the app (or
/// bringing it back) removes them, which also clears ones for rooms that
/// closed while the phone was off. The cloud's silent `room_gone` push
/// removes them without the app (RoomNotifications.kt, AppDelegate.swift).
class RoomNotifications {
  static const _channel = MethodChannel('gamenight/notifications');

  static Future<void> clear() async {
    if (kIsWeb ||
        ![TargetPlatform.android, TargetPlatform.iOS]
            .contains(defaultTargetPlatform)) {
      return;
    }
    try {
      await _channel.invokeMethod('clearRooms');
    } catch (_) {
      // Notifications are optional.
    }
  }
}
