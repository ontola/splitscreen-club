import 'dart:io';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/app_state.dart';
import 'package:gamenight/theme.dart';
import 'package:gamenight/widgets/name_dialog.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// Set to a folder to save the dialog as PNGs while testing.
final shots = Platform.environment['NAME_DIALOG_SHOTS'];

void main() {
  setUpAll(() async {
    if (shots == null) return;
    final loader = FontLoader('Outfit');
    for (final w in [400, 500, 600, 700, 800]) {
      loader.addFont(rootBundle.load('assets/fonts/Outfit-$w.ttf'));
    }
    await loader.load();
  });

  Future<AppState> open(WidgetTester tester, Size size, double keyboard,
      {double textScale = 1}) async {
    SharedPreferences.setMockInitialValues({});
    final state = AppState(await SharedPreferences.getInstance());
    addTearDown(state.dispose);
    tester.view
      ..devicePixelRatio = 2
      ..physicalSize = size * 2
      ..viewInsets = FakeViewPadding(bottom: keyboard * 2);
    tester.platformDispatcher.textScaleFactorTestValue = textScale;
    addTearDown(tester.view.reset);
    addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
    await tester.pumpWidget(MaterialApp(
        debugShowCheckedModeBanner: false,
        theme: gameNightTheme(),
        home: Scaffold(
            body: Builder(
                builder: (context) => TextButton(
                    onPressed: () => askName(context, state),
                    child: const Text('open'))))));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    return state;
  }

  for (final (label, size, keyboard, scale) in [
    ('phone', const Size(390, 844), 336.0, 1.0),
    ('small', const Size(360, 640), 300.0, 1.0),
    ('large-text', const Size(360, 740), 320.0, 1.5),
    ('landscape', const Size(740, 360), 200.0, 1.0),
  ]) {
    testWidgets('button stays clear of the name field: $label', (tester) async {
      final state = await open(tester, size, keyboard, textScale: scale);
      Future<void> shot(String name) async {
        if (shots == null) return;
        await expectLater(find.byType(MaterialApp),
            matchesGoldenFile(Uri.file('$shots/$label-$name.png')));
      }

      await shot('empty');
      expect(find.text('Type your name'), findsOneWidget);
      expect(find.text(state.name), findsNothing);
      await tester.enterText(find.byType(TextField), 'Alexandra de Vriessss');
      await tester.pumpAndSettle();
      await shot('typed');
      expect(tester.takeException(), isNull);
      final field = tester.getRect(find.byType(TextField));
      final button = tester.getRect(find.byType(FilledButton));
      expect(field.overlaps(button), isFalse);
      expect(button.bottom, lessThanOrEqualTo(size.height - keyboard));
      // The whole field is in view above the button, not scrolled away.
      expect(field.bottom, lessThanOrEqualTo(button.top));
      expect(tester.getRect(find.byType(SingleChildScrollView)).top,
          lessThanOrEqualTo(field.top));
      await tester.tap(find.text('Join room'));
      await tester.pumpAndSettle();
      await tester.pump(const Duration(milliseconds: 300));
      expect(state.name, 'Alexandra de Vriessss'.substring(0, 20));
    });
  }
}
