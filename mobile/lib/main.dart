import 'dart:async';
import 'dart:ui' show PlatformDispatcher;

import 'package:app_links/app_links.dart';
import 'package:flutter/material.dart';
import 'package:flutter/foundation.dart'
    show kIsWeb, LicenseRegistry, LicenseEntryWithLineBreaks;
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'api.dart' show ApiError;
import 'app_update.dart';
import 'app_state.dart';
import 'push_notifications.dart';
import 'room_notifications.dart';
import 'link.dart';
import 'layout.dart';
import 'player_face.dart';
import 'navigation/browse_page.dart';
import 'navigation/browser_history.dart';
import 'navigation/open_website.dart';
import 'navigation/website_session.dart';
import 'focus_policy.dart';
import 'reports.dart';
import 'report_scope.dart';
import 'diagnostics.dart';
import 'screens/feedback_screen.dart';
import 'screens/about_screen.dart';
import 'screens/assistant_screen.dart';
import 'screens/mods_screen.dart';
import 'screens/game_screen.dart';
import 'screens/host_screen.dart';
import 'screens/player_screen.dart';
import 'screens/room_screen.dart';
import 'screens/sign_in_screen.dart';
import 'storage/own_games.dart';
import 'storage/phone_store.dart';
import 'theme.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  SystemChrome.setSystemUIOverlayStyle(gameNightSystemUi);
  LicenseRegistry.addLicense(() async* {
    yield LicenseEntryWithLineBreaks([
      'Bungee',
    ], await rootBundle.loadString('assets/fonts/OFL-Bungee.txt'));
    yield LicenseEntryWithLineBreaks([
      'Outfit',
    ], await rootBundle.loadString('assets/fonts/OFL-Outfit.txt'));
  });
  final prefs = await SharedPreferences.getInstance();
  if (kIsWeb) await migrateWebsiteRoom(prefs);
  await PhoneStore.start(prefs);
  final push = await FirebasePushDevice.create();
  final state = AppState(prefs, pushDevice: push);
  OwnGames.useCloud(state.cloud);
  final reports = ReportService(
    prefs,
    requestHeaders: state.cloud.browserMutationHeaders,
    context: () => {
      if (state.hostedRoom?.current ??
              state.session?.currentGame ??
              state.companion?.game
          case final String game)
        'game': game,
    },
  );
  Diagnostics.onFailure = reports.captureFailure;
  FlutterError.onError = (details) {
    FlutterError.presentError(details);
    reports.captureError(
      details.exception,
      details.stack ?? StackTrace.current,
      source: 'flutter',
    );
  };
  PlatformDispatcher.instance.onError = (error, stack) {
    reports.captureError(error, stack);
    return false;
  };
  reports.start();
  if (state.host != null || state.inHostedRoom) state.startPolling();
  final accountLoading = state.loadAccount();
  final links = AppLinks();
  Uri? first;
  try {
    first = kIsWeb ? Uri.base : await links.getInitialLink();
  } catch (_) {
    Diagnostics.failure('Could not read the app launch link');
  }
  runApp(
    GameNightApp(
      state: state,
      pushDevice: push,
      links: links.uriLinkStream,
      initialLink: first,
      accountLoading: accountLoading,
      reports: reports,
    ),
  );
}

class GameNightApp extends StatefulWidget {
  final AppState state;
  final PushDevice? pushDevice;
  final ReportService? reports;

  /// Links that open the app, e.g. from the sign-in email.
  final Stream<Uri>? links;
  final Uri? initialLink;
  final Future<void>? accountLoading;
  const GameNightApp({
    super.key,
    required this.state,
    this.pushDevice,
    this.links,
    this.initialLink,
    this.accountLoading,
    this.reports,
  });

  @override
  State<GameNightApp> createState() => _GameNightAppState();
}

class _GameNightAppState extends State<GameNightApp> {
  final _navigator = GlobalKey<NavigatorState>();
  final _homeKey = GlobalKey<_HomeScreenState>();
  final _feedbackGame = FeedbackGameContext();
  int _selectedTab = 0;
  StreamSubscription<String>? _pushOpened;
  StreamSubscription<String>? _pushForeground;

  /// The About page is open, so no sidebar tab shows as current.
  /// The sidebar page open on top of the tabs (about, host, get-app).
  String? _page;
  BrowserNavigation? _history;

  @override
  void initState() {
    super.initState();
    unawaited(RoomNotifications.clear());
    final push = widget.pushDevice;
    if (push != null) {
      _pushOpened = push.opened.listen((_) => unawaited(_openPushRoom()));
      _pushForeground = push.foreground.listen((text) {
        final context = _navigator.currentState?.overlay?.context;
        if (context != null && context.mounted) {
          ScaffoldMessenger.of(context)
              .showSnackBar(SnackBar(content: Text(text)));
        }
      });
      WidgetsBinding.instance.addPostFrameCallback((_) async {
        try {
          if (await push.initialRoom() != null) await _openPushRoom();
        } catch (_) {
          /* Push is optional. */
        }
      });
    }
    final initial = widget.initialLink;
    if (initial != null &&
        Uri.tryParse(initial.fragment)?.path == '/assistant') {
      WidgetsBinding.instance.addPostFrameCallback((_) async {
        await widget.accountLoading;
        if (mounted && widget.state.assistantAvailable) _assistant();
      });
    }
    if (kIsWeb) {
      _history = BrowserNavigation(
        navigatorKey: _navigator,
        fullscreen: () => widget.state.companionFullscreen,
        setFullscreen: widget.state.setCompanionFullscreen,
      );
      widget.state.addListener(_fullscreenChanged);
      _selectedTab = _history!.tab;
    }
  }

  Future<void> _openPushRoom() async {
    await widget.accountLoading;
    if (!mounted) return;
    _selectDestination(0);
    await widget.state.findHostedRoom();
    if (widget.state.inHostedRoom) await widget.state.refreshHostedRoom();
  }

  void _fullscreenChanged() => _history?.fullscreenChanged();

  @override
  void dispose() {
    _pushOpened?.cancel();
    _pushForeground?.cancel();
    widget.state.removeListener(_fullscreenChanged);
    _history?.dispose();
    super.dispose();
  }

  Widget _home() => HomeScreen(
    key: _homeKey,
    onMore: _menu,
    onTabChanged: (tab) {
      if (mounted && _selectedTab != tab) {
        setState(() => _selectedTab = tab);
      }
    },
    state: widget.state,
    links: widget.links,
    initialLink: widget.initialLink,
    accountLoading: widget.accountLoading,
    reports: widget.reports,
    history: _history,
  );

  void _feedback() {
    final reports = widget.reports;
    if (reports == null) return;
    final game = _feedbackGame.game;
    _navigator.currentState?.push(
      MaterialPageRoute<void>(
        settings: const RouteSettings(name: 'feedback'),
        builder: (_) => FeedbackScreen(reports: reports, initialGame: game),
      ),
    );
  }

  void _assistant() {
    _navigator.currentState?.push(
      MaterialPageRoute<void>(
        settings: const RouteSettings(name: 'assistant'),
        builder: (_) => AssistantScreen(state: widget.state),
      ),
    );
  }

  void _mods() {
    _navigator.currentState?.push(
      MaterialPageRoute<void>(
        settings: const RouteSettings(name: 'mods'),
        builder: (_) => ModsScreen(state: widget.state),
      ),
    );
  }

  /// Opens a page from the logo or the sidebar once; the sidebar marks it
  /// instead of a tab while it is open.
  void _openPage(String name, WidgetBuilder builder) {
    final navigator = _navigator.currentState;
    if (navigator == null) return;
    String? top;
    navigator.popUntil((route) {
      top = route.settings.name;
      return true;
    });
    if (top == name) return;
    setState(() => _page = name);
    navigator
        .push(
          MaterialPageRoute<void>(
            settings: RouteSettings(name: name),
            builder: builder,
          ),
        )
        .whenComplete(() {
          if (mounted && _page == name) setState(() => _page = null);
        });
  }

  void _about() => _openPage(
    'about',
    (_) => AboutScreen(
      state: widget.state,
      onHost: _host,
      onDocs: () => _openWebsite('/docs'),
      onScan: () {
        _selectDestination(0);
        _homeKey.currentState?._roomKey.currentState?.scan();
      },
    ),
  );

  Future<void> _host() async =>
      _openPage('host', (_) => HostScreen(cloud: widget.state.cloud));

  void _signIn() =>
      _openPage('sign-in', (_) => SignInScreen(state: widget.state));

  void _getApp() => _openPage('get-app', (_) => const GetAppScreen());

  void _menu() {
    final context = _navigator.currentState?.overlay?.context;
    if (context == null) return;
    // Eight rows plus the iPhone home bar are taller than a sheet's default
    // 9/16 of the screen: the last rows were cut off. Let it grow and scroll.
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      useSafeArea: true,
      builder: (context) => SafeArea(
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (widget.state.assistantAvailable)
                ListTile(
                  leading: const Icon(Icons.auto_awesome),
                  title: const Text('Assistant'),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () {
                    Navigator.pop(context);
                    _assistant();
                  },
                ),
              if (widget.state.assistantAvailable)
                ListTile(
                  leading: const Icon(Icons.extension_outlined),
                  title: const Text('Mods'),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () {
                    Navigator.pop(context);
                    _mods();
                  },
                ),
              if (!widget.state.signedIn)
                ListTile(
                  key: const ValueKey('menu-sign-in'),
                  leading: const Icon(Icons.login),
                  title: const Text('Sign in'),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () {
                    Navigator.pop(context);
                    _signIn();
                  },
                ),
              ListTile(
                key: const ValueKey('menu-host'),
                leading: const Icon(Icons.tv),
                title: const Text('Host a room'),
                trailing: const Icon(Icons.chevron_right),
                onTap: () {
                  Navigator.pop(context);
                  _host();
                },
              ),
              if (GetAppScreen.offered)
                ListTile(
                  key: const ValueKey('menu-get-app'),
                  leading: const Icon(Icons.install_mobile),
                  title: const Text('Get the app'),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () {
                    Navigator.pop(context);
                    _getApp();
                  },
                ),
              if (widget.reports != null)
                ListTile(
                  leading: const Icon(Icons.feedback_outlined),
                  title: const Text('Feedback'),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: () {
                    Navigator.pop(context);
                    _feedback();
                  },
                ),
              ListTile(
                key: const ValueKey('menu-discord'),
                leading: const Icon(Icons.forum_outlined),
                title: const Text('Discord'),
                trailing: const Icon(Icons.open_in_new),
                onTap: () {
                  Navigator.pop(context);
                  openDiscord();
                },
              ),
              WebsiteLinks(
                onOpen: (path) {
                  Navigator.pop(context);
                  _openWebsite(path);
                },
              ),
            ],
          ),
        ),
      ),
    );
  }

  Future<void> _openWebsite(String path) =>
      openWebsite(widget.state.cloud, path);

  void _selectDestination(int tab) {
    _navigator.currentState?.popUntil((route) => route.isFirst);
    _homeKey.currentState?._selectTab(tab);
  }

  Widget _sidebar() => Material(
    color: GnColors.bg,
    child: ListView(
      key: const ValueKey('desktop-sidebar'),
      padding: const EdgeInsets.fromLTRB(12, 24, 12, 20),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(0, 0, 0, 20),
          child: _BrandButton(
            onTap: _about,
            padding: const EdgeInsets.fromLTRB(10, 4, 8, 4),
            child: const Row(
              children: [
                GameNightLogo(size: 28),
                SizedBox(width: 9),
                Expanded(
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    alignment: Alignment.centerLeft,
                    child: GameNightWordmark(
                      key: ValueKey('app-brand'),
                      size: 19,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
        for (final entry in [
          (0, 'Room', Icons.meeting_room_outlined, Icons.meeting_room),
          (1, 'Games', Icons.sports_esports_outlined, Icons.sports_esports),
        ])
          _SidebarItem(
            key: ValueKey('desktop-tab-${entry.$1}'),
            label: entry.$2,
            icon: Icon(_selectedTab == entry.$1 ? entry.$4 : entry.$3),
            selected: _page == null && _selectedTab == entry.$1,
            onTap: () => _selectDestination(entry.$1),
          ),
        _SidebarItem(
          key: const ValueKey('desktop-tab-2'),
          label: 'You',
          icon: FittedBox(
            child: PlayerFaceIcon(
              face: widget.state.face,
              skin: widget.state.skinColor,
            ),
          ),
          selected: _page == null && _selectedTab == 2,
          onTap: () => _selectDestination(2),
        ),
        if (!widget.state.signedIn)
          _SidebarItem(
            key: const ValueKey('desktop-sign-in'),
            label: 'Sign in',
            icon: const Icon(Icons.login),
            selected: _page == 'sign-in',
            onTap: _signIn,
          ),
        _SidebarItem(
          key: const ValueKey('desktop-host'),
          label: 'Host a room',
          icon: const Icon(Icons.tv),
          selected: _page == 'host',
          onTap: _host,
        ),
        if (GetAppScreen.offered)
          _SidebarItem(
            key: const ValueKey('desktop-get-app'),
            label: 'Get the app',
            icon: const Icon(Icons.download_outlined),
            selected: _page == 'get-app',
            onTap: _getApp,
          ),
        const _SidebarHeading('Help'),
        if (widget.state.assistantAvailable)
          _SidebarItem(
            label: 'Assistant',
            icon: const Icon(Icons.auto_awesome_outlined),
            onTap: _assistant,
          ),
        if (widget.state.assistantAvailable)
          _SidebarItem(
            label: 'Mods',
            icon: const Icon(Icons.extension_outlined),
            onTap: _mods,
          ),
        if (widget.reports != null)
          _SidebarItem(
            label: 'Feedback',
            icon: const Icon(Icons.feedback_outlined),
            onTap: _feedback,
          ),
        _SidebarItem(
          key: const ValueKey('desktop-discord'),
          label: 'Discord',
          icon: const Icon(Icons.forum_outlined),
          external: true,
          onTap: openDiscord,
        ),
        const SizedBox(height: 16),
        WebsiteLinks(onOpen: _openWebsite),
      ],
    ),
  );

  @override
  Widget build(BuildContext context) => MaterialApp(
    navigatorKey: kIsWeb ? null : _navigator,
    title: 'Splitscreen Club',
    debugShowCheckedModeBanner: false,
    theme: gameNightTheme(),
    builder: (context, child) => FocusTraversalGroup(
      policy: LaidOutReadingOrderPolicy(),
      child: ListenableBuilder(
        listenable: widget.state,
        builder: (context, _) {
          final desktop = MediaQuery.sizeOf(context).width >= 900;
          final fullscreen = widget.state.companionFullscreen;
          return AnnotatedRegion<SystemUiOverlayStyle>(
            value: gameNightSystemUi,
            child: ReportScope(
              reports: widget.reports,
              gameContext: _feedbackGame,
              child: ColoredBox(
                color: GnColors.bg,
                child: SafeArea(
                  bottom: false,
                  // Navigator stays at the same tree position on resize. All pushed
                  // pages live inside this shell, including face, sign-in and feedback.
                  child: Row(
                    textDirection: TextDirection.rtl,
                    children: [
                      Expanded(
                        child: Column(
                          verticalDirection: VerticalDirection.up,
                          children: [
                            Expanded(
                              child: _history == null
                                  ? child!
                                  : Navigator(
                                      key: _navigator,
                                      observers: [_history!.observer],
                                      onGenerateRoute: (_) =>
                                          MaterialPageRoute<void>(
                                            settings: const RouteSettings(
                                              name: '/',
                                            ),
                                            builder: (_) => _home(),
                                          ),
                                    ),
                            ),
                            Visibility(
                              visible: !desktop && !fullscreen,
                              child: Material(
                                color: GnColors.bg,
                                child: Padding(
                                  padding: const EdgeInsets.fromLTRB(
                                    8,
                                    4,
                                    8,
                                    4,
                                  ),
                                  child: Row(
                                    children: [
                                      Expanded(
                                        child: Align(
                                          alignment: Alignment.centerLeft,
                                          child: _BrandButton(
                                            onTap: _about,
                                            child: const Row(
                                              mainAxisSize: MainAxisSize.min,
                                              children: [
                                                GameNightLogo(size: 28),
                                                SizedBox(width: 8),
                                                Flexible(
                                                  child: FittedBox(
                                                    fit: BoxFit.scaleDown,
                                                    alignment:
                                                        Alignment.centerLeft,
                                                    child: GameNightWordmark(
                                                      key: ValueKey(
                                                        'app-brand',
                                                      ),
                                                      size: 21,
                                                    ),
                                                  ),
                                                ),
                                              ],
                                            ),
                                          ),
                                        ),
                                      ),
                                      if (widget.reports != null &&
                                          MediaQuery.sizeOf(context).width <
                                              440)
                                        Semantics(
                                          container: true,
                                          label: 'Feedback',
                                          button: true,
                                          excludeSemantics: true,
                                          onTap: _feedback,
                                          child: IconButton(
                                            onPressed: _feedback,
                                            icon: const Icon(
                                              Icons.feedback_outlined,
                                            ),
                                          ),
                                        ),
                                      if (widget.reports != null &&
                                          MediaQuery.sizeOf(context).width >=
                                              440)
                                        TextButton.icon(
                                          onPressed: _feedback,
                                          icon: const Icon(
                                            Icons.feedback_outlined,
                                            size: 20,
                                          ),
                                          label: const Text('Feedback'),
                                        ),
                                    ],
                                  ),
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                      SizedBox(
                        width: desktop && !fullscreen ? 248 : 0,
                        child: desktop && !fullscreen ? _sidebar() : null,
                      ),
                    ],
                  ),
                ),
              ),
            ),
          );
        },
      ),
    ),
    home: kIsWeb ? null : _home(),
  );
}

class HomeScreen extends StatefulWidget {
  final ValueChanged<int>? onTabChanged;

  /// The phone's More tab: assistant and website links, in a sheet.
  final VoidCallback? onMore;
  final AppState state;
  final BrowserNavigation? history;
  final ReportService? reports;
  final Stream<Uri>? links;
  final Uri? initialLink;
  final Future<void>? accountLoading;
  const HomeScreen({
    super.key,
    required this.state,
    this.onTabChanged,
    this.onMore,
    this.history,
    this.links,
    this.initialLink,
    this.accountLoading,
    this.reports,
  });

  @override
  State<HomeScreen> createState() => _HomeScreenState();
}

class _HomeScreenState extends State<HomeScreen> with WidgetsBindingObserver {
  int _tab = 0;
  String? _openedFor;
  String? _requestedGame;
  final _roomKey = GlobalKey<RoomScreenState>();
  StreamSubscription<Uri>? _links;

  @override
  void initState() {
    super.initState();
    _tab = widget.history?.tab ?? 0;
    final requested =
        widget.initialLink?.queryParameters['game'] ??
        widget.state.prefs.getString('requested_game');
    if (requested != null &&
        RegExp(r'^[a-z0-9][a-z0-9-]{0,79}$').hasMatch(requested)) {
      _requestedGame = requested;
      widget.state.prefs.setString('requested_game', requested);
    }
    widget.history?.addListener(_historyChanged);
    widget.state.showRoomTab = () => _selectTab(0);
    WidgetsBinding.instance.addObserver(this);
    widget.state.addListener(_followGame);
    _links = widget.links?.listen(_onLink);
    final first = widget.initialLink;
    if (first != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _onLink(first));
    }
  }

  @override
  void dispose() {
    widget.history?.removeListener(_historyChanged);
    WidgetsBinding.instance.removeObserver(this);
    _links?.cancel();
    widget.state.removeListener(_followGame);
    super.dispose();
  }

  void _historyChanged() {
    if (mounted && _tab != widget.history?.tab) {
      setState(() => _tab = widget.history!.tab);
      widget.onTabChanged?.call(_tab);
    }
  }

  void _selectTab(int tab) {
    if (widget.history case final history?) {
      history.selectTab(tab);
    } else if (_tab != tab) {
      setState(() => _tab = tab);
      widget.onTabChanged?.call(_tab);
    }
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.hidden) {
      widget.state.backgrounded();
    }
    if (state == AppLifecycleState.resumed) {
      widget.state.resumed();
      unawaited(RoomNotifications.clear());
      unawaited(widget.reports?.flush());
      if (widget.state.cloud.browserCookies) {
        unawaited(widget.state.loadAccount());
      } else {
        unawaited(widget.state.findHostedRoom());
        unawaited(widget.state.refreshFaces());
      }
    }
  }

  /// The link in the sign-in email opens the app and signs in here.
  Future<void> _onLink(Uri uri) async {
    await widget.accountLoading;
    if (!mounted) return;
    final link = SignInLink.parse(uri);
    if (link == null) {
      // Only trusted GameNight links can ask the app to join a room.
      if (uri.scheme != 'https' || !hostedOrigins.contains(uri.origin)) return;
      try {
        final room = parseHostLink(uri.toString());
        if (room.roomCode == null && room.pair == null) return;
        if (mounted) _selectTab(0);
        await _roomKey.currentState?.openLink(uri.toString());
      } on LinkError {
        // Not a room invitation.
      }
      return;
    }
    String message;
    try {
      message = await widget.state.signInWithLink(link);
    } on ApiError catch (e) {
      message = e.message;
    }
    if (mounted) toast(context, message);
  }

  /// Bring up a game's phone screen the moment that game starts, once per
  /// play, so players never have to go looking for it. Store and playlist
  /// pages close for it; a page with unsaved work stays open on top.
  void _followGame() {
    final play = widget.state.currentPlay;
    if (_requestedGame != null &&
        (widget.state.hostedRoom?.connected == true ||
            widget.state.session?.linked == true)) {
      // The game page they came for goes first, not the running game.
      if (widget.state.companionFullscreen) {
        widget.state.setCompanionFullscreen(false);
      }
      _openedFor = play?.key;
      _selectTab(1);
      return;
    }
    if (play == null) {
      _openedFor = null;
    } else if (widget.state.companion?.game == play.game &&
        play.key != _openedFor) {
      _openedFor = play.key;
      _selectTab(0);
      _roomKey.currentState?.showCurrentGame();
      if (widget.state.companionFullscreen) {
        Navigator.of(context).popUntil(
          (route) => route.settings.name != browsePage.name,
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.state,
      builder: (context, _) {
        widget.reports?.screen = const ['room', 'games', 'you'][_tab];
        final wide = MediaQuery.sizeOf(context).width >= 900;
        final fullscreen = widget.state.companionFullscreen;
        final linked = widget.state.inHostedRoom
            ? widget.state.hostedRoom?.connected ?? false
            : widget.state.session?.linked ?? false;
        final pages = [
          RoomScreen(
            key: _roomKey,
            state: widget.state,
            initialSection:
                Uri.tryParse(widget.initialLink?.fragment ?? '')
                        ?.queryParameters['section'] ==
                    'playlist'
                ? 1
                : 0,
          ),
          GameScreen(
            catalogOnly: true,
            requestedGame: _tab == 1 ? _requestedGame : null,
            onRequestedGameOpened: () {
              _requestedGame = null;
              widget.state.prefs.remove('requested_game');
            },
            state: widget.state,
            onJoin: () => _selectTab(0),
          ),
          PlayerScreen(state: widget.state),
        ];
        return PopScope(
          canPop: !widget.state.companionFullscreen,
          onPopInvokedWithResult: (didPop, result) {
            if (!didPop && widget.state.companionFullscreen) {
              widget.state.setCompanionFullscreen(false);
            }
          },
          child: Scaffold(
            body: SafeArea(
              child: Column(
                children: [
                  UpdateBanner(),
                  Expanded(
                    child: ContentWidth(
                      maxWidth: fullscreen ? double.infinity : 1440,
                      child: IndexedStack(index: _tab, children: pages),
                    ),
                  ),
                ],
              ),
            ),
            bottomNavigationBar: fullscreen || wide
                ? null
                : DecoratedBox(
                    decoration: const BoxDecoration(
                      border: Border(
                        top: BorderSide(color: GnColors.border, width: 1),
                      ),
                    ),
                    child: Padding(
                      padding: const EdgeInsets.only(top: 1),
                      child: NavigationBar(
                        selectedIndex: _tab,
                        onDestinationSelected: (tab) =>
                            tab == 3 ? widget.onMore?.call() : _selectTab(tab),
                        destinations: [
                          NavigationDestination(
                            icon: Badge(
                              isLabelVisible: linked,
                              backgroundColor: GnColors.ok,
                              smallSize: 8,
                              child: const Icon(Icons.qr_code_scanner),
                            ),
                            label: 'Room',
                          ),
                          NavigationDestination(
                            icon: Badge(
                              isLabelVisible: widget.state.companion != null,
                              backgroundColor: GnColors.ok,
                              smallSize: 8,
                              child: const Icon(Icons.sports_esports),
                            ),
                            label: 'Games',
                          ),
                          NavigationDestination(
                            icon: PlayerFaceIcon(
                              face: widget.state.face,
                              skin: widget.state.skinColor,
                            ),
                            label: 'You',
                          ),
                          if (widget.onMore != null)
                            const NavigationDestination(
                              icon: Icon(Icons.more_horiz),
                              label: 'More',
                            ),
                        ],
                      ),
                    ),
                  ),
          ),
        );
      },
    );
  }
}

/// Small caps label above a group of sidebar items.
class _SidebarHeading extends StatelessWidget {
  final String text;
  const _SidebarHeading(this.text);

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(14, 24, 14, 8),
    child: Text(
      text.toUpperCase(),
      style: const TextStyle(
        color: GnColors.muted,
        fontSize: 11,
        fontWeight: FontWeight.w700,
        letterSpacing: 1.2,
      ),
    ),
  );
}

/// One sidebar button. Every item shares the same height, padding, icon
/// slot and rounded highlight, whether it is a tab, an action or a link.
class _SidebarItem extends StatelessWidget {
  final String label;
  final Widget icon;
  final VoidCallback onTap;
  final bool selected;
  final bool external;
  const _SidebarItem({
    super.key,
    required this.label,
    required this.icon,
    required this.onTap,
    this.selected = false,
    this.external = false,
  });

  @override
  Widget build(BuildContext context) {
    final foreground = selected ? Colors.white : GnColors.text;
    return Padding(
      padding: const EdgeInsets.only(bottom: 4),
      child: Semantics(
        button: true,
        selected: selected,
        child: Material(
          color: selected ? GnColors.button : Colors.transparent,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(12),
            side: BorderSide(
              color: selected
                  ? GnColors.accent.withValues(alpha: .6)
                  : Colors.transparent,
            ),
          ),
          clipBehavior: Clip.antiAlias,
          child: InkWell(
            onTap: onTap,
            hoverColor: Colors.white.withValues(alpha: .06),
            focusColor: Colors.white.withValues(alpha: .1),
            highlightColor: Colors.white.withValues(alpha: .08),
            splashColor: GnColors.accent.withValues(alpha: .25),
            child: SizedBox(
              height: 46,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 14),
                child: Row(
                  children: [
                    IconTheme.merge(
                      data: IconThemeData(
                        size: 22,
                        color: selected ? Colors.white : GnColors.muted,
                      ),
                      child: SizedBox.square(dimension: 24, child: icon),
                    ),
                    const SizedBox(width: 14),
                    Expanded(
                      child: Text(
                        label,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          color: foreground,
                          fontSize: 15,
                          fontWeight: selected
                              ? FontWeight.w700
                              : FontWeight.w500,
                        ),
                      ),
                    ),
                    if (external)
                      const Icon(
                        Icons.open_in_new,
                        size: 15,
                        color: GnColors.muted,
                      ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

/// The logo and wordmark; a tap opens the About page.
class _BrandButton extends StatelessWidget {
  final Widget child;
  final VoidCallback onTap;
  final EdgeInsets padding;
  const _BrandButton({
    required this.child,
    required this.onTap,
    this.padding = const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
  });

  @override
  Widget build(BuildContext context) => Semantics(
    button: true,
    label: 'About Splitscreen Club',
    excludeSemantics: true,
    child: InkWell(
      key: const ValueKey('about-button'),
      onTap: onTap,
      borderRadius: BorderRadius.circular(12),
      child: Padding(padding: padding, child: child),
    ),
  );
}

/// The website's pages (developer portal, docs, privacy, terms): small
/// muted links under the menu, not menu items. Hosting, joining and the
/// games are what the menu is for.
class WebsiteLinks extends StatelessWidget {
  final void Function(String path) onOpen;
  const WebsiteLinks({super.key, required this.onOpen});

  static const pages = [
    ('/developers', 'Developers'),
    ('/docs', 'Docs'),
    ('/docs/privacy', 'Privacy'),
    ('/docs/terms', 'Terms'),
  ];

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.fromLTRB(16, 8, 16, 16),
    child: Wrap(
      spacing: 4,
      runSpacing: 0,
      children: [
        for (final (path, label) in pages)
          TextButton(
            style: TextButton.styleFrom(
              foregroundColor: GnColors.muted,
              minimumSize: const Size(0, 36),
              padding: const EdgeInsets.symmetric(horizontal: 8),
              textStyle: const TextStyle(
                fontFamily: 'Outfit',
                fontSize: 13,
                fontWeight: FontWeight.w600,
              ),
            ),
            onPressed: () => onOpen(path),
            child: Text(label),
          ),
      ],
    ),
  );
}
