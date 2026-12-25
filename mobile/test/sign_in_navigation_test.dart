import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/account.dart';
import 'package:gamenight/app_state.dart';
import 'package:gamenight/main.dart';
import 'package:gamenight/screens/player_screen.dart';
import 'package:gamenight/screens/sign_in_screen.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'account_test.dart' show FakeCloud;

void main() {
  for (final entry in ['code', 'link']) {
    final viaLink = entry == 'link';
    testWidgets('optional profile sign-in by $entry keeps the home route',
        (tester) async {
      SharedPreferences.setMockInitialValues({});
      final cloud = FakeCloud();
      final state = AppState(await SharedPreferences.getInstance(),
          cloud: CloudApi(client: cloud.client));
      final links = StreamController<Uri>();
      addTearDown(links.close);
      await tester.pumpWidget(GameNightApp(state: state, links: links.stream));
      await tester.tap(find.text('You'));
      await tester.pumpAndSettle();
      final email = find.descendant(
          of: find.byType(PlayerScreen),
          matching: find.byKey(const ValueKey('sign-in-email')));
      await tester.scrollUntilVisible(email, 200,
          scrollable: find
              .descendant(
                  of: find.byType(PlayerScreen),
                  matching: find.byType(Scrollable))
              .first);
      await tester.enterText(email, 'test@example.com');
      // The keyboard's send key emails the code, like the button.
      await tester.testTextInput.receiveAction(TextInputAction.send);
      await tester.pumpAndSettle();
      if (viaLink) {
        links.add(
            Uri.parse('https://splitscreen.club/auth/app#code=123456'));
        links.add(
            Uri.parse('https://splitscreen.club/auth/app#code=123456'));
      } else {
        await tester.enterText(
            find.descendant(
                of: find.byType(PlayerScreen),
                matching: find.byKey(const ValueKey('sign-in-code'))),
            '123456');
      }
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.byType(NavigationBar), findsOneWidget);
      expect(state.signedIn, isTrue);
      expect(state.inHostedRoom, isFalse);
      expect(cloud.calls.where((c) => c == 'POST /v1/rooms/join'), isEmpty);
      expect(cloud.calls.where((c) => c == 'POST /auth/email/verify'),
          hasLength(1));
      await tester.tap(find.text('Room'));
      await tester.pumpAndSettle();
      expect(find.text('Scan the QR on the TV'), findsOneWidget);
      await tester.pumpWidget(const SizedBox());
      state.dispose();
    });
  }

  testWidgets('a returning player signs in from the sidebar', (tester) async {
    tester.view.physicalSize = const Size(1280, 900);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    SharedPreferences.setMockInitialValues({});
    final state = AppState(await SharedPreferences.getInstance(),
        cloud: CloudApi(client: FakeCloud().client));
    await tester.pumpWidget(GameNightApp(state: state));
    final entry = find.byKey(const ValueKey('desktop-sign-in'));
    await tester.tap(entry);
    await tester.pumpAndSettle();
    final page = find.byType(SignInScreen);
    Finder field(String key) =>
        find.descendant(of: page, matching: find.byKey(ValueKey(key)));
    await tester.enterText(field('sign-in-email'), 'test@example.com');
    await tester.tap(field('sign-in-send'));
    await tester.pumpAndSettle();
    expect(
        find.descendant(
            of: page, matching: find.textContaining('6-digit code')),
        findsOneWidget);
    // The sixth digit signs in, without another tap.
    await tester.enterText(field('sign-in-code'), '123456');
    await tester.pumpAndSettle();
    expect(state.signedIn, isTrue);
    expect(page, findsNothing);
    expect(entry, findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });
}
