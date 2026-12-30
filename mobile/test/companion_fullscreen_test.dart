import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gamenight/account.dart';
import 'package:gamenight/api.dart';
import 'package:gamenight/app_state.dart';
import 'package:gamenight/main.dart';
import 'package:gamenight/navigation/browse_page.dart';
import 'package:gamenight/screens/playlist_screen.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';
import 'package:webview_flutter_platform_interface/webview_flutter_platform_interface.dart';

class PhonePlatform extends WebViewPlatform {
  final loads = <Uri>[];
  @override
  PlatformNavigationDelegate createPlatformNavigationDelegate(
          PlatformNavigationDelegateCreationParams params) =>
      PhoneNavigation(params);
  @override
  PlatformWebViewController createPlatformWebViewController(
          PlatformWebViewControllerCreationParams params) =>
      PhoneController(params, loads);
  @override
  PlatformWebViewWidget createPlatformWebViewWidget(
          PlatformWebViewWidgetCreationParams params) =>
      PhoneWidget(params);
}

class PhoneNavigation extends PlatformNavigationDelegate {
  PhoneNavigation(super.params) : super.implementation();
  @override
  Future<void> setOnPageFinished(PageEventCallback onPageFinished) async {}
}

class PhoneController extends PlatformWebViewController {
  PhoneController(super.params, this.loads) : super.implementation();
  final List<Uri> loads;
  @override
  Future<void> setJavaScriptMode(JavaScriptMode mode) async {}
  @override
  Future<void> setBackgroundColor(Color color) async {}
  @override
  Future<void> addJavaScriptChannel(JavaScriptChannelParams params) async {}
  @override
  Future<void> setPlatformNavigationDelegate(
    PlatformNavigationDelegate handler,
  ) async {}
  @override
  Future<void> loadRequest(LoadRequestParams params) async {
    loads.add(params.uri);
  }
}

class PhoneWidget extends PlatformWebViewWidget {
  PhoneWidget(super.params) : super.implementation();
  @override
  Widget build(BuildContext context) => const ColoredBox(
        color: Color(0xff163c32),
        child: Center(
            child: SingleChildScrollView(
                padding: EdgeInsets.all(32),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Icon(Icons.style, color: Color(0xffd7c48c), size: 64),
                    SizedBox(height: 24),
                    Text('Phone screen preview',
                        style:
                            TextStyle(fontSize: 24, color: Color(0xfff5efdf))),
                    SizedBox(height: 12),
                    Text('Test game content',
                        style: TextStyle(color: Color(0xffd7c48c))),
                  ],
                ))),
      );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(() async {
    final fonts = Platform.environment['ROOM_PREVIEW_FONTS'];
    if (fonts == null) return;
    for (final family in ['Roboto', 'Ahem']) {
      final loader = FontLoader(family)
        ..addFont(File('$fonts/Roboto-Regular.ttf')
            .readAsBytes()
            .then((b) => ByteData.sublistView(b)));
      await loader.load();
    }
    await (FontLoader('MaterialIcons')
          ..addFont(rootBundle.load('fonts/MaterialIcons-Regular.otf')))
        .load();
  });
  testWidgets(
      'full screen preserves phone connection and Back restores app navigation',
      (tester) async {
    SharedPreferences.setMockInitialValues(
        {'cloud_token': 'test-only', 'hosted_room': true});
    final room = {
      'status': 'connected',
      'room_code': 'TEST42',
      'players': 2,
      'fresh': true,
      'discovery': {
        'current': 'pocket-aces',
        'games': [],
        'playlist': {'entries': []}
      }
    };
    final state = AppState(await SharedPreferences.getInstance(),
        cloud: CloudApi(
            client:
                MockClient((_) async => http.Response(jsonEncode(room), 200))));
    state.hostedRoom = HostedRoom(room);
    state.phoneScreen = const Companion(
        game: 'pocket-aces',
        title: 'Pocket Aces',
        url: '/v1/companion/test-only/index.html');
    final platform = PhonePlatform();
    WebViewPlatform.instance = platform;
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    final boundaryKey = GlobalKey();
    await tester.pumpWidget(
        RepaintBoundary(key: boundaryKey, child: GameNightApp(state: state)));
    await tester.pumpAndSettle();
    expect(platform.loads, hasLength(1));
    expect(state.companionFullscreen, isTrue,
        reason: 'A game that is on opens full screen by itself');
    expect(find.byType(NavigationBar), findsNothing);
    await tester.tap(find.byTooltip('Exit full screen'));
    await tester.pumpAndSettle();
    for (final size in [
      const Size(1280, 900),
      const Size(1920, 1080),
      const Size(390, 844)
    ]) {
      tester.view.physicalSize = size;
      await tester.pumpAndSettle();
      expect(find.byType(NavigationBar),
          size.width >= 900 ? findsNothing : findsOneWidget);
      expect(find.byKey(const ValueKey('desktop-sidebar')),
          size.width >= 900 ? findsOneWidget : findsNothing);
      expect(platform.loads, hasLength(1),
          reason: 'Resizing keeps the private game mounted');
      expect(tester.takeException(), isNull);
    }
    expect(find.byType(NavigationBar), findsOneWidget);
    // The game's name and its buttons share one line.
    final line = tester.getCenter(find.byTooltip('Full screen')).dy;
    expect(tester.getCenter(find.text('Pocket Aces')).dy, closeTo(line, 2));
    expect(tester.getCenter(find.byTooltip('Playlist')).dy, line);
    await tester.tap(find.byTooltip('Playlist'));
    await tester.pumpAndSettle();
    expect(find.byType(PlaylistScreen), findsOneWidget);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(platform.loads, hasLength(1),
        reason: 'The playlist opens over the private game');
    await tester.tap(find.byTooltip('Full screen'));
    await tester.pumpAndSettle();
    expect(state.companionFullscreen, isTrue);
    expect(find.byKey(const ValueKey('app-brand')), findsNothing);
    expect(find.byType(NavigationBar), findsNothing);
    expect(find.byType(SegmentedButton<int>), findsNothing);
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    expect(platform.loads, hasLength(1),
        reason: 'Expanding must not reload the private phone page');
    final directory = Platform.environment['ROOM_PREVIEW_DIR'];
    if (directory != null) {
      await tester.runAsync(() async {
        final boundary = boundaryKey.currentContext!.findRenderObject()!
            as RenderRepaintBoundary;
        final image = await boundary.toImage(pixelRatio: 2);
        final data = await image.toByteData(format: ui.ImageByteFormat.png);
        await Directory(directory).create(recursive: true);
        await File('$directory/companion-fullscreen.png')
            .writeAsBytes(data!.buffer.asUint8List());
        image.dispose();
      });
    }
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(state.companionFullscreen, isFalse);
    expect(find.byType(NavigationBar), findsOneWidget);
    expect(platform.loads, hasLength(1));
    await tester.tap(find.byTooltip('Full screen'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Exit full screen'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('app-brand')), findsOneWidget);
    state.setCompanionFullscreen(true);
    state.phoneScreen = null;
    state.notifyListeners();
    await tester.pumpAndSettle();
    expect(state.companionFullscreen, isFalse);
    expect(find.byType(NavigationBar), findsOneWidget);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });

  testWidgets('each new game opens full screen once, leaving it lasts',
      (tester) async {
    SharedPreferences.setMockInitialValues(
        {'cloud_token': 'test-only', 'hosted_room': true});
    Map<String, dynamic> room(String? game, [String? session]) => {
          'status': 'connected',
          'room_code': 'TEST42',
          'players': 2,
          'fresh': true,
          'discovery': {
            'current': game,
            if (session != null)
              'session': {'id': session, 'game': game, 'phase': 'running'},
            'games': [],
            'playlist': {'entries': []}
          }
        };
    var status = room(null);
    Map<String, dynamic> phone = {'game': null};
    final state = AppState(await SharedPreferences.getInstance(),
        cloud: CloudApi(
            client: MockClient((request) async => http.Response(
                jsonEncode(
                    request.url.path == '/v1/rooms/companion' ? phone : status),
                200))));
    state.hostedRoom = HostedRoom(status);
    WebViewPlatform.instance = PhonePlatform();
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    Future<void> show(Map<String, dynamic> next, String? game,
        [String token = 'a']) async {
      status = next;
      phone = game == null
          ? {'game': null}
          : {
              'game': game,
              'title': game,
              'url': '/v1/companion/$token/index.html'
            };
      await state.refreshHostedRoom();
      await tester.pumpAndSettle();
    }

    await tester.pumpWidget(GameNightApp(state: state));
    await tester.pumpAndSettle();
    expect(state.companionFullscreen, isFalse);

    // A game starts while this player is elsewhere, on a store page.
    await tester.tap(find.descendant(
        of: find.byType(NavigationBar), matching: find.text('Games')));
    await tester.pumpAndSettle();
    final navigator = tester.state<NavigatorState>(find.byType(Navigator));
    unawaited(navigator.push(MaterialPageRoute<void>(
        settings: browsePage,
        builder: (_) => const Scaffold(body: Text('Store page')))));
    await tester.pumpAndSettle();
    await show(room('goose-trail', 's1'), 'goose-trail');
    expect(find.text('Store page'), findsNothing);
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    expect(find.byType(NavigationBar), findsNothing);

    // A new private address or a dropped page is still the same game.
    await show(room('goose-trail', 's1'), 'goose-trail', 'b');
    expect(state.companionFullscreen, isTrue);

    // Leaving full screen holds, also through those.
    await tester.tap(find.byTooltip('Exit full screen'));
    await tester.pumpAndSettle();
    await tester.tap(find.descendant(
        of: find.byType(NavigationBar), matching: find.text('Games')));
    await tester.pumpAndSettle();
    await show(room('goose-trail', 's1'), null);
    await show(room('goose-trail', 's1'), 'goose-trail', 'c');
    expect(state.companionFullscreen, isFalse);
    expect(
        tester.widget<NavigationBar>(find.byType(NavigationBar)).selectedIndex,
        1,
        reason: 'Stays on the tab the player chose');

    // The same game again, and another game, both open full screen.
    await show(room('goose-trail', 's2'), 'goose-trail', 'd');
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    await tester.tap(find.byTooltip('Exit full screen'));
    await tester.pumpAndSettle();
    await show(room('pocket-aces', 's3'), 'pocket-aces', 'e');
    expect(find.byTooltip('Exit full screen'), findsOneWidget);

    // A game without a phone page shows the app.
    await show(room('sideways', 's4'), null);
    expect(state.companionFullscreen, isFalse);
    expect(find.byType(NavigationBar), findsOneWidget);

    // A page with work on it stays on top.
    unawaited(navigator.push(MaterialPageRoute<void>(
        builder: (_) => const Scaffold(body: Text('Drawing')))));
    await tester.pumpAndSettle();
    await show(room('goose-trail', 's5'), 'goose-trail', 'f');
    expect(find.text('Drawing'), findsOneWidget);
    navigator.pop();
    await tester.pumpAndSettle();
    expect(find.byTooltip('Exit full screen'), findsOneWidget);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });

  testWidgets('the phone page loads once while the room keeps playing',
      (tester) async {
    // A phone that also remembers a Splitscreen Club PC on this Wi-Fi, where
    // it is not linked: that PC's answer says nothing about the online room.
    SharedPreferences.setMockInitialValues({
      'cloud_token': 'test-only',
      'hosted_room': true,
      'host': 'http://192.168.1.20:7913',
    });
    String? game = 'goose-trail';
    Map<String, dynamic>? phone = {
      'game': 'goose-trail',
      'title': 'Goose Trail',
      'url': '/v1/companion/a/index.html'
    };
    final state = AppState(await SharedPreferences.getInstance(),
        apiFactory: (base) => GameNightApi(base,
            client: MockClient((_) async => http.Response('{}', 200))),
        cloud: CloudApi(
            client: MockClient((request) async => http.Response(
                jsonEncode(request.url.path == '/v1/rooms/companion'
                    ? phone ?? {'game': null}
                    : {
                        'status': 'connected',
                        'room_code': 'TEST42',
                        'players': 2,
                        'fresh': true,
                        'discovery': {
                          'current': game,
                          if (game != null)
                            'session': {
                              'id': 's1',
                              'game': game,
                              'phase': 'running'
                            },
                          'games': [],
                          'playlist': {'entries': []}
                        }
                      }),
                200))));
    final platform = PhonePlatform();
    WebViewPlatform.instance = platform;
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    var now = DateTime(2026, 12, 29, 16);
    state.clock = () => now;
    // One background check, as every 4 seconds, drawing between its parts.
    Future<void> poll() async {
      now = now.add(const Duration(seconds: 4));
      await state.refreshSession();
      await tester.pump();
      await state.refreshHostedRoom();
      await tester.pump();
    }

    await state.refreshHostedRoom();
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.pumpAndSettle();
    expect(platform.loads, hasLength(1));
    for (var i = 0; i < 5; i++) {
      await poll();
    }
    expect(platform.loads, hasLength(1),
        reason: 'The PC on the Wi-Fi must not take the page away');

    // The host's line to the cloud drops and comes back: same page.
    final page = phone;
    phone = null;
    await poll();
    await poll();
    phone = page;
    await poll();
    expect(platform.loads, hasLength(1));
    expect(state.companionFullscreen, isTrue);

    // Gone for good, though the game still runs.
    phone = null;
    for (var i = 0; i < 6; i++) {
      await poll();
    }
    expect(state.companion, isNull);

    // The end of the game takes the page away at once.
    phone = page;
    await poll();
    expect(state.companion, isNotNull);
    phone = null;
    game = null;
    await poll();
    expect(state.companion, isNull);
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });

  testWidgets("the lobby's pad sits under the room page", (tester) async {
    SharedPreferences.setMockInitialValues(
        {'cloud_token': 'test-only', 'hosted_room': true});
    final room = {
      'status': 'connected',
      'room_code': 'TEST42',
      'players': 2,
      'fresh': true,
      'discovery': {
        'games': [],
        'playlist': {'entries': []}
      }
    };
    final asked = <Uri>[];
    final state = AppState(await SharedPreferences.getInstance(),
        cloud: CloudApi(client: MockClient((request) async {
      asked.add(request.url);
      return http.Response(
          jsonEncode(request.url.path == '/v1/rooms/companion'
              ? {
                  'game': 'game-room',
                  'title': 'Room',
                  'lobby': true,
                  'url': '/v1/companion/test-only/index.html'
                }
              : room),
          200);
    })));
    state.hostedRoom = HostedRoom(room);
    final platform = PhonePlatform();
    WebViewPlatform.instance = platform;
    tester.view.physicalSize = const Size(390, 844);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(GameNightApp(state: state));
    await tester.pumpAndSettle();
    await state.refreshHostedRoom();
    await tester.pumpAndSettle();
    expect(
        asked.where((url) =>
            url.path == '/v1/rooms/companion' &&
            url.queryParameters['lobby'] == '1'),
        isNotEmpty);
    expect(state.companion, isNull, reason: 'the room is no game');
    expect(find.byKey(const ValueKey('room-pad')), findsOneWidget);
    expect(find.byType(NavigationBar), findsOneWidget);
    expect(platform.loads, hasLength(1));
    await state.refreshHostedRoom();
    await tester.pumpAndSettle();
    expect(platform.loads, hasLength(1), reason: 'the pad stays connected');
    state.phoneScreen = null;
    state.notifyListeners();
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('room-pad')), findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox());
    state.dispose();
  });
}
