import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/companion/haptics.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  const channel = MethodChannel('gamenight/haptics');
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;

  test("a page's pattern reaches the phone's own vibrator", () async {
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(channel, (call) async => calls.add(call));
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await PageHaptics.vibrate('[60, 40, 60]');
    await PageHaptics.vibrate('30');
    expect(calls.map((c) => (c.arguments as Map)['pattern']), [
      [60, 40, 60],
      [30],
    ]);
  });

  test('what a page sends is checked', () {
    expect(PageHaptics.parse('nonsense'), isNull);
    expect(PageHaptics.parse('["60"]'), isNull);
    expect(PageHaptics.parse('[]'), isNull);
    expect(PageHaptics.parse('[-5, 99999]'), [0, 400]);
    expect(PageHaptics.parse('[${List.filled(50, 10).join(',')}]'), hasLength(20));
  });
}
