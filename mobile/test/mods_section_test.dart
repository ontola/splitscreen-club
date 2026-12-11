import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/account.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:gamenight/room_controls.dart';
import 'package:gamenight/screens/mods_section.dart';

class FakeControls extends RoomControls {
  @override
  Object get target => this;
  List<TableMod>? listed = const [
    TableMod(id: 'fast-1', title: 'Fast monsters', seat: 0, player: 'Joep'),
    TableMod(id: 'mine-2', title: 'Fire tome', seat: 1, mine: true, on: true),
  ];
  final switched = <(String, String, int?, bool)>[];

  @override
  Future<List<TableMod>?> mods(String game) async => listed;

  @override
  Future<void> switchMod(String game, TableMod mod, bool on) async {
    switched.add((game, mod.id, mod.seat, on));
    listed = [
      for (final m in listed!)
        m.id == mod.id
            ? TableMod(
                id: m.id,
                title: m.title,
                seat: m.seat,
                player: m.player,
                mine: m.mine,
                on: on)
            : m
    ];
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  testWidgets('everyone\'s mods at the table switch on and off while playing',
      (tester) async {
    final controls = FakeControls();
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: ModsSection(
      controls: controls,
      game: 'spellstorm',
    ))));
    await tester.pumpAndSettle();
    expect(find.text('Fast monsters'), findsOneWidget);
    expect(find.text('By Joep'), findsOneWidget);
    expect(find.text('Yours'), findsOneWidget);
    // Not signed in: no New mod button.
    expect(find.byKey(const ValueKey('new-mod')), findsNothing);

    await tester.tap(find.byKey(const ValueKey('mod-fast-1')));
    await tester.pumpAndSettle();
    expect(controls.switched, [('spellstorm', 'fast-1', 0, true)]);
    expect(
        tester
            .widget<SwitchListTile>(find.byKey(const ValueKey('mod-fast-1')))
            .value,
        isTrue);

    // Not signed in (no cloud): no menu to change or share.
    expect(find.byTooltip('More for Fire tome'), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('a room without mods shows no section', (tester) async {
    final controls = FakeControls()..listed = null;
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: ModsSection(controls: controls, game: 'spellstorm'))));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('mods-section')), findsNothing);
    await tester.pumpWidget(const SizedBox());
  });

  testWidgets('outside a room your own mods are listed, switched off',
      (tester) async {
    final cloud = CloudApi(
        base: Uri.parse('https://cloud.test'),
        token: 't',
        browserCookies: false,
        client: MockClient((r) async {
          expect(r.url.path, '/v1/me/mods');
          expect(r.url.queryParameters['game'], 'spellstorm');
          return http.Response(
              '{"mods":[{"id":"fire-1","title":"Fire tome"}]}', 200,
              headers: {'content-type': 'application/json'});
        }));
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: SingleChildScrollView(
                child: ModsSection(
                    game: 'spellstorm', cloud: cloud, signedIn: true)))));
    await tester.pumpAndSettle();
    expect(find.text('Fire tome'), findsOneWidget);
    expect(
        tester
            .widget<SwitchListTile>(find.byKey(const ValueKey('mod-fire-1')))
            .onChanged,
        isNull);
    expect(find.text('Join a room to switch a mod on while you play.'),
        findsOneWidget);
    expect(find.byKey(const ValueKey('new-mod')), findsOneWidget);
    await tester.pumpWidget(const SizedBox());
  });
}
