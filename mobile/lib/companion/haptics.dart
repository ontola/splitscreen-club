import 'dart:convert';

import 'package:flutter/services.dart';

/// Vibration for games' phone pages. A web view only passes on
/// `navigator.vibrate` after a tap on the page, and never on an iPhone, so
/// the app takes the call over and vibrates itself.
abstract final class PageHaptics {
  static const _channel = MethodChannel('gamenight/haptics');

  /// The name of the page's channel to the app.
  static const jsChannel = 'AppHaptics';

  /// Runs in the page: `navigator.vibrate` becomes a message to the app.
  static const script =
      "navigator.vibrate = (p) => { $jsChannel.postMessage(JSON.stringify(p)); return true; };";

  /// A pattern as `navigator.vibrate` takes it (milliseconds on, off, on...),
  /// from a page, so checked: at most 20 parts of 400 ms.
  static List<int>? parse(String message) {
    final Object? value;
    try {
      value = jsonDecode(message);
    } on FormatException {
      return null;
    }
    final parts = value is List ? value : [value];
    if (parts.isEmpty || parts.any((p) => p is! num || !p.isFinite)) return null;
    return [for (final p in parts.take(20)) (p as num).round().clamp(0, 400)];
  }

  static Future<void> vibrate(String message) async {
    final pattern = parse(message);
    if (pattern == null) return;
    try {
      await _channel.invokeMethod('vibrate', {'pattern': pattern});
    } on MissingPluginException {
      // iOS has no patterns: one knock for each part that is on.
      for (var i = 0; i < pattern.length; i += 2) {
        if (pattern[i] == 0) continue;
        await (pattern[i] < 25 ? HapticFeedback.selectionClick() : HapticFeedback.heavyImpact());
        if (i + 1 < pattern.length) await Future<void>.delayed(Duration(milliseconds: pattern[i] + pattern[i + 1]));
      }
    }
  }
}
