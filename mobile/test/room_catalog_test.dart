import 'dart:convert';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/catalog.dart';
import 'package:gamenight/room_controls.dart';
import 'package:gamenight/screens/catalog_view.dart';
import 'package:gamenight/theme.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';

/// A room whose host has these games, as /api/games says.
class HostControls extends RoomControls {
  final List<HostGame> library;
  HostControls(this.library);

  @override
  Object get target => this;

  @override
  Future<List<HostGame>> games() async => library;

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  testWidgets(
      'in a room the list is exactly the host library: shelf-only games, '
      'demos that do not fit yet, no store games the host lacks',
      (tester) async {
    Catalog.instance = Catalog(
        client: MockClient((r) async => http.Response(
            r.url.path.endsWith('/v1/catalog')
                ? jsonEncode([
                    {'id': 'spaceracer', 'title': 'Space Racer'},
                    {'id': 'ballkickers', 'title': 'Ballkickers'},
                    {
                      'id': 'dead-miles',
                      'title': 'Dead Miles',
                      'listing': 'demo'
                    },
                  ])
                : '[]',
            r.url.path.endsWith('/v1/catalog') ? 200 : 404)));
    final controls = HostControls(const [
      HostGame(id: 'warp-game-room', title: 'Game Room', playable: true),
      HostGame(id: 'dead-miles', state: 'unavailable'),
      HostGame(id: 'spaceracer', playable: true),
      HostGame(id: 'god-game', state: 'unavailable'),
      HostGame(id: 'hexstead', title: 'Hexstead', playable: true),
    ]);
    await tester.pumpWidget(MaterialApp(
        theme: gameNightTheme(),
        home: Scaffold(
            body: SingleChildScrollView(
                child: CatalogSection(controls: controls)))));
    await tester.pumpAndSettle();
    final cards = tester.widgetList<GameCard>(find.byType(GameCard));
    // What fits first, then the rest, each in the host's order, as the
    // room's shelf shows them.
    expect(cards.map((c) => c.game.id),
        ['spaceracer', 'hexstead', 'dead-miles', 'god-game']);
    expect(cards.map((c) => c.game.title),
        ['Space Racer', 'Hexstead', 'Dead Miles', 'God Game']);
    await tester.pumpWidget(const SizedBox());
  });
}
