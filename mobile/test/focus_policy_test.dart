import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/focus_policy.dart';

void main() {
  testWidgets('nodes without a layout go last instead of throwing',
      (tester) async {
    final top = FocusNode(), bottom = FocusNode(), waiting = FocusNode();
    addTearDown(() {
      top.dispose();
      bottom.dispose();
      waiting.dispose();
    });
    await tester.pumpWidget(Directionality(
      textDirection: TextDirection.ltr,
      child: Column(children: [
        Focus(focusNode: top, child: const SizedBox(width: 10, height: 10)),
        Focus(focusNode: bottom, child: const SizedBox(width: 10, height: 10)),
      ]),
    ));
    final policy = LaidOutReadingOrderPolicy();
    expect(LaidOutReadingOrderPolicy.hasSize(waiting), isFalse);
    expect(policy.sortDescendants([bottom, waiting, top], top),
        [top, bottom, waiting]);
    expect(policy.sortDescendants([bottom, top], top), [top, bottom]);
  });
}
