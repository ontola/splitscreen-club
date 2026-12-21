import 'package:flutter/widgets.dart';

/// Reading order, except for focus nodes that have no size yet.
///
/// When the browser window gains focus, Flutter web sorts the app's focus
/// nodes by their position. If that happens before the first layout (the
/// page opened from a link or QR code already has focus), measuring a node
/// throws "Bad state: RenderBox was not laid out". That was the unreadable
/// "flutter: minified:hX" in Sentry, 27 times during one game night. Nodes
/// that are not laid out yet keep their order at the end instead.
class LaidOutReadingOrderPolicy extends ReadingOrderTraversalPolicy {
  LaidOutReadingOrderPolicy({super.requestFocusCallback});

  static bool hasSize(FocusNode node) {
    final object = node.context?.findRenderObject();
    if (object == null || !object.attached) return false;
    return object is! RenderBox || object.hasSize;
  }

  @override
  Iterable<FocusNode> sortDescendants(
    Iterable<FocusNode> descendants,
    FocusNode currentNode,
  ) {
    final measured = <FocusNode>[], waiting = <FocusNode>[];
    for (final node in descendants) {
      (hasSize(node) ? measured : waiting).add(node);
    }
    if (waiting.isEmpty) return super.sortDescendants(descendants, currentNode);
    return [...super.sortDescendants(measured, currentNode), ...waiting];
  }
}
