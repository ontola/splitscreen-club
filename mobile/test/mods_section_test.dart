import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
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
    final edited = <String>[];
    await tester.pumpWidget(MaterialApp(
        home: Scaffold(
            body: ModsSection(
                controls: controls,
                game: 'spellstorm',
                onEdit: (id, _) => edited.add(id)))));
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

    // Only your own mod can be changed with the Assistant.
    await tester.tap(find.byTooltip('Change Fire tome with the Assistant'));
    expect(edited, ['mine-2']);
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
}
