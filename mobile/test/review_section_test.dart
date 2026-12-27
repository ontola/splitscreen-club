import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/account.dart';
import 'package:gamenight/room_controls.dart';
import 'package:gamenight/screens/review_section.dart';
import 'package:gamenight/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// A room whose host gets the build a little after it was asked for.
class HostControls extends RoomControls {
  List<HostGame> library = const [];
  final started = <String>[];

  @override
  Object get target => this;
  @override
  Future<List<HostGame>> games() async => library;
  @override
  Future<void> playNext(String game, {bool start = false}) async {
    if (start) started.add(game);
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  late List<Map<String, dynamic>> decisions;
  late String scan;
  late bool waiting;

  CloudApi cloud() => CloudApi(
      token: 'test',
      client: MockClient((r) async {
        if (r.method == 'POST') {
          decisions.add(jsonDecode(r.body) as Map<String, dynamic>);
          if (decisions.last['action'] != 'test') waiting = false;
          return http.Response('{"state":"live","game":{}}', 200);
        }
        return http.Response(
            jsonEncode({
              'waiting': [
                if (waiting)
                  {
                    'id': 'orbit',
                    'game': {
                      'title': 'Orbit',
                      'tagline': 'Pass the moon',
                      'developer': 'Studio',
                      'players': {'min': 2, 'max': 4}
                    },
                    'builds': [
                      {
                        'id': 'b1',
                        'platform': 'windows',
                        'scan': {'state': scan, 'detail': 'Win.Trojan.Test'}
                      }
                    ],
                    'review': {'contact': 'dev@example.com'}
                  }
              ]
            }),
            200);
      }));

  Future<void> open(WidgetTester tester, RoomControls? controls) async {
    final api = cloud();
    addTearDown(api.close);
    await tester.pumpWidget(MaterialApp(
        theme: gameNightTheme(),
        home: Scaffold(
            body: SingleChildScrollView(
                child: ReviewSection(cloud: api, controls: () => controls)))));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('review-orbit')));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.byKey(const ValueKey('review-play')));
    await tester.pumpAndSettle();
  }

  setUp(() {
    decisions = [];
    scan = 'clean';
    waiting = true;
  });

  testWidgets(
      'one tap gets the game to the TV and starts it, then it goes live',
      (tester) async {
    final room = HostControls();
    await open(tester, room);
    expect(find.text('No malware found'), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey('review-play')));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(decisions.single, {'action': 'test'});
    expect(find.text('Getting the game to the TV…'), findsOneWidget);
    expect(room.started, isEmpty);

    room.library = const [HostGame(id: 'orbit', reason: 'Needs 2 players')];
    await tester.pump(const Duration(seconds: 3));
    await tester.pump();
    expect(find.textContaining('Needs 2 players'), findsOneWidget);
    room.library = const [HostGame(id: 'orbit', playable: true)];
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(room.started, ['orbit']);
    expect(find.text('It starts on the TV.'), findsOneWidget);

    await tester.tap(find.text('Put live'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Put live'));
    await tester.pumpAndSettle();
    expect(decisions.last, {
      'action': 'publish',
      'builds': ['b1']
    });
    expect(find.text('Orbit is live'), findsOneWidget);
    expect(find.text('Waiting for your review'), findsNothing);
  });

  testWidgets('sending back needs a message', (tester) async {
    await open(tester, HostControls());
    await tester.tap(find.text('Send back'));
    await tester.pumpAndSettle();
    final send = find.widgetWithText(FilledButton, 'Send');
    expect(tester.widget<FilledButton>(send).onPressed, isNull);
    await tester.enterText(find.byType(TextField), 'Player 2 cannot join');
    await tester.pump();
    await tester.tap(send);
    await tester.pumpAndSettle();
    expect(
        decisions.single, {'action': 'return', 'note': 'Player 2 cannot join'});
  });

  testWidgets('outside a room it says how to get to a TV', (tester) async {
    await open(tester, null);
    await tester.tap(find.byKey(const ValueKey('review-play')));
    await tester.pump();
    expect(
        find.textContaining('Join a Splitscreen Club first'), findsOneWidget);
    expect(decisions, isEmpty);
  });

  testWidgets('possible malware cannot be played or put live', (tester) async {
    scan = 'infected';
    await open(tester, HostControls());
    expect(find.text('Possible malware: Win.Trojan.Test'), findsOneWidget);
    for (final button in [
      find.byKey(const ValueKey('review-play')),
      find.widgetWithText(OutlinedButton, 'Put live')
    ]) {
      expect(tester.widget<ButtonStyleButton>(button).onPressed, isNull);
    }
  });
}
