/// Only static operation descriptions belong here, never request bodies or URLs.
class Diagnostics {
  static void Function(String message)? onFailure;
  static void failure(String message) {
    try {
      onFailure?.call(message);
    } catch (_) {/* Reporting cannot break play. */}
  }

  /// An API path without its query and without ids (room codes, uuids,
  /// numbers), so one route reads the same in every report:
  /// `/v1/rooms/ABC234/seat` becomes `/v1/rooms/:id/seat`. The cloud groups
  /// its own errors per route the same way.
  static String route(String path) {
    final bare = path.split(RegExp('[?#]')).first;
    return bare.split('/').map((s) {
      final digits = s.isNotEmpty && RegExp(r'^\d+$').hasMatch(s);
      final idLike = s.length >= 6 &&
          (RegExp(r'\d').hasMatch(s) || s.length >= 24) &&
          RegExp(r'^[A-Za-z0-9_-]+$').hasMatch(s);
      return digits || idLike ? ':id' : s;
    }).join('/');
  }
}
