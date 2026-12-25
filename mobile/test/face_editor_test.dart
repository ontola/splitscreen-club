import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/app_state.dart';
import 'package:gamenight/avatar.dart';
import 'package:gamenight/character.dart';
import 'package:gamenight/main.dart';
import 'package:gamenight/screens/face_editor_screen.dart';
import 'package:gamenight/screens/player_screen.dart';
import 'package:shared_preferences/shared_preferences.dart';

Future<AppState> _state([Map<String, Object> prefs = const {}]) async {
  SharedPreferences.setMockInitialValues(prefs);
  return AppState(await SharedPreferences.getInstance());
}

FaceCanvasPainter _canvasPainter(WidgetTester tester) => tester
    .widgetList<CustomPaint>(find.descendant(
        of: find.byType(FaceEditorScreen), matching: find.byType(CustomPaint)))
    .map((p) => p.painter)
    .whereType<FaceCanvasPainter>()
    .single;

/// Paints [painter] at one device pixel per grid cell and returns RGBA bytes.
Future<Uint8List> _render(FaceCanvasPainter painter) async {
  final recorder = ui.PictureRecorder();
  painter.paint(Canvas(recorder), const Size(48, 48));
  final image = await recorder.endRecording().toImage(48, 48);
  return (await image.toByteData(format: ui.ImageByteFormat.rawRgba))!
      .buffer
      .asUint8List();
}

List<int> _pixel(Uint8List rgba, int x, int y) {
  final i = (y * 48 + x) * 4;
  return rgba.sublist(i, i + 4);
}

void main() {
  // Decode the bundled body on the real clock, before any widget test caches it.
  setUpAll(() async {
    TestWidgetsFlutterBinding.ensureInitialized();
    expect(await CharacterSprite.bundled(), isNotNull);
  });

  testWidgets('the You tab opens a full-screen editor and Save returns',
      (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final state = await _state();
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.tap(find.text('You'));
    await tester.pumpAndSettle();

    await tester.scrollUntilVisible(find.text('Edit face'), 200,
        scrollable: find.byType(Scrollable).first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Edit face'));
    await tester.pumpAndSettle();
    expect(find.byType(FaceEditorScreen), findsOneWidget);
    // The editor covers the tabs and the canvas spans the screen width.
    expect(find.byType(NavigationBar).hitTestable(), findsNothing);
    final canvas = tester.getSize(find.byKey(const ValueKey('face-canvas')));
    expect(canvas.width, greaterThan(330));
    expect(canvas.width, canvas.height);
    for (final label in ['Draw', 'Erase', 'Fill', 'Undo', 'Clear', 'Random']) {
      expect(find.text(label).hitTestable(), findsOneWidget, reason: label);
    }
    expect(find.text('Body guide').hitTestable(), findsOneWidget);

    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.byType(FaceEditorScreen), findsNothing);
    expect(find.byType(PlayerScreen), findsOneWidget);
    state.dispose();
  });

  testWidgets('You tab: name first, one colour per row, tap to change',
      (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final state = await _state();
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.tap(find.text('You'));
    await tester.pumpAndSettle();
    final name = tester.getTopLeft(find.byType(TextField).first).dy;
    expect(name, lessThan(tester.getTopLeft(find.text('Edit face')).dy));
    // Signing in comes right under the player, before the faces.
    expect(tester.getTopLeft(find.text('Edit face')).dy,
        lessThan(tester.getTopLeft(find.text('Sign in or create an account')).dy));
    await tester.scrollUntilVisible(find.text('Your faces'), 200,
        scrollable: find.byType(Scrollable).first);
    expect(tester.getTopLeft(find.text('Sign in or create an account')).dy,
        lessThan(tester.getTopLeft(find.text('Your faces')).dy));
    expect(find.text('Backup'), findsNothing);
    expect(find.byType(ColorSwatches), findsNothing);

    await tester.scrollUntilVisible(find.text('Player colour'), 200,
        scrollable: find.byType(Scrollable).first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Player colour'));
    await tester.pumpAndSettle();
    await tester.tap(find.bySemanticsLabel('#7ddf64'));
    await tester.pumpAndSettle();
    expect(state.clothingColor, '#7ddf64');
    expect(find.byType(ColorSwatches), findsNothing);

    // New opens the editor; the face only joins your faces on Save.
    final before = state.artworks.length;
    await tester.scrollUntilVisible(find.text('New'), 200,
        scrollable: find.byType(Scrollable).first);
    await tester.ensureVisible(find.text('New'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New'));
    await tester.pumpAndSettle();
    expect(find.byType(FaceEditorScreen), findsOneWidget);
    expect(state.artworks.length, before);
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(state.artworks.length, before + 1);
    await tester.pump(const Duration(seconds: 1));
    state.dispose();
  });

  testWidgets('a new face left without saving is not kept', (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final state = await _state();
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.tap(find.text('You'));
    await tester.pumpAndSettle();
    final before = state.artworks.length;
    await tester.scrollUntilVisible(find.text('New'), 200,
        scrollable: find.byType(Scrollable).first);
    await tester.ensureVisible(find.text('New'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('New'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('Save this face?'), findsOneWidget);
    await tester.tap(find.text('Discard'));
    await tester.pumpAndSettle();
    expect(find.byType(FaceEditorScreen), findsNothing);
    expect(state.artworks.length, before);
    state.dispose();
  });

  testWidgets('drawing changes the face only on Save', (tester) async {
    final state = await _state();
    final before = List.of(state.face);
    await tester.pumpWidget(MaterialApp(
        home: Builder(
            builder: (context) => TextButton(
                onPressed: () => FaceEditorScreen.open(context, state),
                child: const Text('open')))));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Clear'));
    await tester.pump();
    expect(state.face, before, reason: 'nothing is saved while drawing');

    final canvas = find.byKey(const ValueKey('face-canvas'));
    await tester.tapAt(tester.getTopLeft(canvas) + const Offset(2, 2));
    await tester.pump();
    await tester.tap(find.text('Undo'));
    await tester.pump();
    await tester.tapAt(tester.getTopLeft(canvas) + const Offset(2, 2));
    await tester.pump();
    expect(state.face, before);

    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle();
    expect(find.byType(FaceEditorScreen), findsNothing);
    expect(state.face[0], drawPalette.first);
    expect(state.face.where((c) => c != null), hasLength(1));
    expect(state.currentArtwork.data, state.face);
    await tester.pump(const Duration(seconds: 1));
    state.dispose();
  });

  testWidgets('Delete face sits next to Edit face and asks first',
      (tester) async {
    tester.view.physicalSize = const Size(1080, 2340);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final state = await _state();
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.tap(find.text('You'));
    await tester.pumpAndSettle();
    expect(find.text('Delete face'), findsNothing,
        reason: 'your only face cannot be deleted');

    state.newArtwork(name: 'Second');
    await tester.pumpAndSettle();
    expect(find.text('Delete face'), findsOneWidget);
    await tester.tap(find.text('Delete face'));
    await tester.pumpAndSettle();
    expect(find.text('Delete Second?'), findsOneWidget);
    await tester.tap(find.text('Keep'));
    await tester.pumpAndSettle();
    expect(state.artworks, hasLength(2));

    await tester.tap(find.text('Delete face'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(state.artworks.map((a) => a.name), isNot(contains('Second')));
    expect(find.text('Delete face'), findsNothing);
    await tester.pump(const Duration(seconds: 1));
    state.dispose();
  });

  testWidgets('the body guide chip toggles the guide and is remembered',
      (tester) async {
    final state = await _state();
    await tester.pumpWidget(MaterialApp(home: FaceEditorScreen(state: state)));
    expect(_canvasPainter(tester).guide, isTrue);

    await tester.tap(find.text('Body guide'));
    await tester.pump();
    expect(_canvasPainter(tester).guide, isFalse);
    expect(state.prefs.getBool(guidePref), isFalse);

    await tester.tap(find.text('Body guide'));
    await tester.pump();
    expect(_canvasPainter(tester).guide, isTrue);
    expect(state.prefs.getBool(guidePref), isTrue);
    state.dispose();
  });

  testWidgets('the body guide shows without joining a Splitscreen Club',
      (tester) async {
    final state = await _state();
    // Tinting the bundled body happens off the fake clock.
    await tester.runAsync(() async {
      await tester
          .pumpWidget(MaterialApp(home: FaceEditorScreen(state: state)));
      for (var i = 0; i < 50 && _canvasPainter(tester).body == null; i++) {
        await Future<void>.delayed(const Duration(milliseconds: 20));
        await tester.pump();
      }
    });
    expect(_canvasPainter(tester).body, isNotNull);
    state.dispose();
  });

  test('the guide visibly changes the canvas', () async {
    final atlas = (await CharacterSprite.bundled())!;
    final body = await CharacterSprite.tint(atlas, '#ff0000', '#f5e9be');
    FaceCanvasPainter painter(bool guide) => FaceCanvasPainter(
        grid: emptyFace(),
        skin: const Color(0xFFF5E9BE),
        body: body,
        guide: guide,
        revision: 0);
    final on = await _render(painter(true)),
        off = await _render(painter(false));

    // Shoulders from the body, in the clothing colour.
    final shoulder = _pixel(on, 20, 44);
    expect(shoulder[0], greaterThan(shoulder[1] + 40));
    expect(_pixel(off, 20, 44), isNot(shoulder));
    // The eye marks and the solid round head.
    expect(_pixel(on, 24, 26), isNot(_pixel(off, 24, 26)));
    expect(_pixel(on, 24, 20), isNot(_pixel(off, 24, 20)));
  });
}
