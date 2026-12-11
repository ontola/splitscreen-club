import 'dart:async';
import 'dart:convert';
// What a player in a room can do from the Game and Playlist tabs: queue a
// game the room's host can play, play or start one next, and change the
// match settings of the current (or loaded next) game.
//
// [RoomControls] is the seam between the screen and where the room lives.
// [LocalRoomControls] talks to a GameNight computer on the same Wi-Fi; a
// hosted (online) room can implement the same interface.
import 'dart:math';

import 'account.dart';
import 'api.dart';
import 'app_state.dart';
import 'catalog.dart';

/// A game the room's host has, and whether the party can play it now.
class HostGame {
  final String id;
  final String? title;

  /// Whether it can be queued: installed (or installing) and fits the party.
  final bool playable;

  /// What the host says about it: "available", "playing", "downloading"…
  final String state;

  /// Why it can't be queued now, in the host's words ("Needs 2 players",
  /// "Plays with a controller"), when the host says.
  final String? reason;

  /// What the host's library says about the game, for games the store
  /// does not list (a local shelf entry, an unreviewed build). Hosts from
  /// before 0.2.654 only send [title] on the local route.
  final String? tagline;
  final int? minPlayers, maxPlayers;

  const HostGame(
      {required this.id,
      this.title,
      this.playable = false,
      this.state = '',
      this.reason,
      this.tagline,
      this.minPlayers,
      this.maxPlayers});

  /// A store card for a game only the host knows: its title (or one made
  /// from the id, "god-game" -> "God Game") and what else the host said.
  CatalogGame toCatalogGame(String catalogId) => CatalogGame(
        id: catalogId,
        title: title != null && title!.trim().isNotEmpty
            ? title!
            : titleFromId(catalogId),
        tagline: tagline ?? '',
        minPlayers: minPlayers,
        maxPlayers: maxPlayers,
        listed: false,
      );

  /// What a phone shows instead of Add to queue.
  String get unavailable =>
      reason ??
      (state == 'unavailable' ? 'Not with these players' : 'Not ready yet');

  static HostGame? fromJson(Object? j) {
    if (j is! Map || j['id'] is! String) return null;
    return HostGame(
      id: j['id'] as String,
      title: j['title'] as String?,
      playable: j['selectable'] == true,
      state: j['state']?.toString() ?? '',
      reason: j['failure'] is String && (j['failure'] as String).isNotEmpty
          ? j['failure'] as String
          : null,
      tagline: j['tagline'] is String ? j['tagline'] as String : null,
      minPlayers: j['min_players'] is int ? j['min_players'] as int : null,
      maxPlayers: j['max_players'] is int ? j['max_players'] as int : null,
    );
  }
}

/// "god-game" -> "God Game", for a host game without a title.
String titleFromId(String id) => id
    .split(RegExp(r'[-_ ]+'))
    .where((w) => w.isNotEmpty)
    .map((w) => w[0].toUpperCase() + w.substring(1))
    .join(' ');

/// A button the game being played offers phones, like "New round".
class GameAction {
  final String key;
  final String label;
  final String description;

  /// Ask "are you sure?" first: it throws away the round being played.
  final bool confirm;

  const GameAction(
      {required this.key,
      required this.label,
      this.description = '',
      this.confirm = false});

  static GameAction? fromJson(Object? j) {
    if (j is! Map || j['key'] is! String || j['label'] is! String) return null;
    return GameAction(
        key: j['key'] as String,
        label: j['label'] as String,
        description:
            j['description'] is String ? j['description'] as String : '',
        confirm: j['confirm'] == true);
  }
}

/// The buttons of the game being played.
class GameActions {
  final String game;
  final String title;
  final List<GameAction> actions;

  const GameActions(
      {required this.game, required this.title, required this.actions});

  static GameActions? fromJson(Object? j) {
    if (j is! Map || j['game'] is! String || j['actions'] is! List) return null;
    final actions = [
      for (final a in j['actions'] as List)
        if (GameAction.fromJson(a) case final action?) action,
    ];
    if (actions.isEmpty) return null;
    return GameActions(
        game: j['game'] as String,
        title:
            j['title'] is String ? j['title'] as String : j['game'] as String,
        actions: actions);
  }
}

/// One line of the room log: who joined, which game started, what changed.
class ActivityEntry {
  final int id;
  final DateTime at;

  /// "joined", "left", "profile", "controller", "phone", "game_started",
  /// "round", "setting" or "game"; unknown kinds from newer hosts are kept.
  final String kind;
  final String text;
  final String? game;

  const ActivityEntry(
      {required this.id,
      required this.at,
      required this.kind,
      required this.text,
      this.game});

  static ActivityEntry? fromJson(Object? j) {
    if (j is! Map || j['text'] is! String || j['at'] is! num) return null;
    return ActivityEntry(
      id: (j['id'] as num?)?.toInt() ?? 0,
      at: DateTime.fromMillisecondsSinceEpoch((j['at'] as num).toInt() * 1000),
      kind: j['kind']?.toString() ?? '',
      text: j['text'] as String,
      game: j['game'] as String?,
    );
  }

  static List<ActivityEntry> listFromJson(Object? j) {
    final list = j is Map && j['entries'] is List ? j['entries'] as List : [];
    return [
      for (final e in list)
        if (fromJson(e) case final entry?) entry
    ];
  }
}

enum SettingKind { toggle, number, choice }

/// One knob the current game lets the party turn.
class Setting {
  final String key;
  final String label;
  final String description;
  final SettingKind kind;

  /// bool for a toggle, int for a number, String for a choice.
  final Object value;
  final int? min;
  final int? max;
  final List<String> options;

  const Setting({
    required this.key,
    required this.label,
    required this.kind,
    required this.value,
    this.description = '',
    this.min,
    this.max,
    this.options = const [],
  });

  static Setting? fromJson(String key, Object? j) {
    if (j is! Map) return null;
    final kind = switch (j['kind']) {
      'toggle' => SettingKind.toggle,
      'number' => SettingKind.number,
      'choice' => SettingKind.choice,
      _ => null,
    };
    final value = j['value'];
    final ok = switch (kind) {
      SettingKind.toggle => value is bool,
      SettingKind.number => value is num,
      SettingKind.choice => value is String,
      null => false,
    };
    if (!ok) return null;
    return Setting(
      key: key,
      label: j['label'] is String ? j['label'] as String : key,
      description: j['description'] is String ? j['description'] as String : '',
      kind: kind!,
      value: value is num ? value.toInt() : value as Object,
      min: (j['min'] as num?)?.toInt(),
      max: (j['max'] as num?)?.toInt(),
      options: j['options'] is List
          ? [for (final o in j['options'] as List) o.toString()]
          : const [],
    );
  }
}

/// The current game's settings, at one revision. Changes are made against
/// that revision, so two phones changing things at once cannot overwrite
/// each other unseen.
class GameSettings {
  final String game;
  final String instance;
  final int revision;
  final bool canUndo;
  final List<Setting> settings;

  /// The game is not being played or warmed up: changes wait for it to start.
  final bool waiting;

  const GameSettings({
    required this.game,
    required this.instance,
    required this.revision,
    this.canUndo = false,
    required this.settings,
    this.waiting = false,
  });

  static GameSettings? fromJson(Object? j) {
    if (j is! Map || j['game'] is! String || j['instance'] is! String) {
      return null;
    }
    final raw = j['settings'] is Map ? j['settings'] as Map : const {};
    final settings = [
      for (final MapEntry(:key, :value) in raw.entries)
        if (Setting.fromJson(key.toString(), value) case final s?) s,
    ];
    if (settings.isEmpty) return null;
    return GameSettings(
      game: j['game'] as String,
      instance: j['instance'] as String,
      revision: (j['revision'] as num?)?.toInt() ?? 0,
      canUndo: j['can_undo'] == true,
      settings: settings,
      waiting: j['waiting'] == true,
    );
  }
}

enum SettingsAction { set, undo, keep }

/// This player's own settings for one game (their character, their stick
/// sensitivity). Nobody else's change, and no revision to race.
class PlayerSettings {
  final String game;
  final String? title;
  final List<Setting> settings;

  const PlayerSettings(
      {required this.game, this.title, required this.settings});

  static PlayerSettings? fromJson(Object? j) {
    if (j is! Map || j['game'] is! String) return null;
    final raw = j['settings'] is Map ? j['settings'] as Map : const {};
    final settings = [
      for (final MapEntry(:key, :value) in raw.entries)
        if (Setting.fromJson(key.toString(), value) case final s?) s,
    ];
    if (settings.isEmpty) return null;
    return PlayerSettings(
        game: j['game'] as String,
        title: j['title'] as String?,
        settings: settings);
  }
}

abstract class RoomControls {
  /// Stable identity across screen rebuilds; changing rooms invalidates edits.
  Object get target;

  /// The games this room's host has. Empty when it cannot say.
  Future<List<HostGame>> games();
  Future<PlaylistView> playlist();
  Future<PlaylistView> movePlaylistEntry(PlaylistView view, int from, int to);
  Future<PlaylistView> removePlaylistEntry(PlaylistView view, int index);

  /// Adds [game] to the end of the room's queue. Never interrupts play.
  Future<void> addToQueue(String game);

  /// Makes [game] the next one up, so it starts loading. With [start] the
  /// current game ends as soon as it has loaded.
  Future<void> playNext(String game, {bool start = false});

  /// The settings of the game being played or warmed up, or null when it
  /// has none. With [game], that game's, when it is played or warmed up.
  Future<GameSettings?> settings({String? game});

  /// Changes settings (or undoes the last change) as this player, against
  /// [current]'s revision. Returns the settings afterwards.
  Future<GameSettings?> applySettings(GameSettings current,
      {Map<String, Object> values = const {},
      SettingsAction action = SettingsAction.set});

  /// This player's own settings for the game being played or warmed up (or
  /// [game]), or null when it has none or the room cannot say.
  Future<PlayerSettings?> playerSettings({String? game}) async => null;

  /// Changes one of this player's own settings. Returns them afterwards.
  Future<PlayerSettings?> setPlayerSetting(
          String game, String key, Object value) async =>
      null;

  /// The room log, oldest first. Empty when the host keeps none yet.
  Future<List<ActivityEntry>> activity();

  /// The buttons the game being played offers, or null when it has none
  /// or the room cannot say.
  Future<GameActions?> actions() async => null;

  /// Presses one of [game]'s buttons as this player. The room log says so.
  Future<void> triggerAction(String game, String key) async =>
      throw const ApiError('This room cannot do that yet.', 409);

  /// The mods of everyone seated for [game], each switched on or off at
  /// this table, or null when this room cannot do mods.
  Future<List<TableMod>?> mods(String game) async => null;

  /// Switches [mod] of [game] on or off at this table, while it plays.
  Future<void> switchMod(String game, TableMod mod, bool on) async =>
      throw const ApiError('This room cannot do that yet.', 409);
}

/// A player's mod (a small change to a game, made with the Assistant), as
/// a table lists it: whose it is and whether it is on here.
class TableMod {
  final String id;
  final String title;

  /// The seat of its maker, or null when they left the table.
  final int? seat;
  final String player;
  final bool mine;
  final bool on;
  const TableMod(
      {required this.id,
      required this.title,
      this.seat,
      this.player = '',
      this.mine = false,
      this.on = false});

  static TableMod? fromJson(Object? j) {
    if (j is! Map || j['id'] is! String) return null;
    return TableMod(
        id: j['id'] as String,
        title: j['title'] is String ? j['title'] as String : j['id'] as String,
        seat: j['seat'] is int ? j['seat'] as int : null,
        player: j['player'] is String ? j['player'] as String : '',
        mine: j['mine'] == true,
        on: j['on'] == true);
  }
}

/// The room on a GameNight computer on this Wi-Fi. The host knows this phone
/// by its profile, which it bound to a character when the phone joined.
class LocalRoomControls implements RoomControls {
  final GameNightApi api;
  final String profile;
  LocalRoomControls(this.api, this.profile);

  // Mods are switched on through the cloud; a room on this Wi-Fi only
  // (no cloud) has none yet.
  @override
  Future<List<TableMod>?> mods(String game) async => null;
  @override
  Future<void> switchMod(String game, TableMod mod, bool on) async =>
      throw const ApiError('This room cannot do that yet.', 409);

  @override
  Object get target => (api, profile);

  String get _query => 'profile=${Uri.encodeQueryComponent(profile)}';

  @override
  Future<PlaylistView> playlist() => api.playlist();
  @override
  Future<PlaylistView> movePlaylistEntry(PlaylistView view, int from, int to) =>
      api.movePlaylistEntry(view, from, to);
  @override
  Future<PlaylistView> removePlaylistEntry(PlaylistView view, int index) =>
      api.removePlaylistEntry(view, index);

  @override
  Future<List<HostGame>> games() async {
    try {
      final j = await api.request('GET', '/api/games?$_query');
      final list =
          j is Map && j['games'] is List ? j['games'] as List : const [];
      return [
        for (final g in list)
          if (HostGame.fromJson(g) case final game?) game
      ];
    } on ApiError catch (e) {
      // Hosts from before this feature, and phones not in the room.
      if (e.status == 404 || e.status == 403) return const [];
      rethrow;
    }
  }

  @override
  Future<void> addToQueue(String game) =>
      api.request('POST', '/api/playlist/queue',
          body: {'profile': profile, 'game': game},
          failure: 'Could not add that game to the queue.');

  @override
  Future<void> playNext(String game, {bool start = false}) => api.request(
      'POST', '/api/playlist/next',
      body: {'profile': profile, 'game': game, 'start': start},
      failure:
          start ? 'Could not start that game.' : 'Could not queue that game.');

  @override
  Future<GameSettings?> settings({String? game}) async {
    final only = game == null ? '' : '&game=${Uri.encodeQueryComponent(game)}';
    try {
      return GameSettings.fromJson(
          await api.request('GET', '/api/settings?$_query$only'));
    } on ApiError catch (e) {
      if (e.status == 404 || e.status == 403) return null;
      rethrow;
    }
  }

  @override
  Future<GameSettings?> applySettings(GameSettings current,
      {Map<String, Object> values = const {},
      SettingsAction action = SettingsAction.set}) async {
    final j = await api.request('POST', '/api/settings',
        body: {
          'profile': profile,
          'game': current.game,
          'command': {
            'action': action.name,
            'instance': current.instance,
            'expected_revision': current.revision,
            'values': values,
          },
        },
        failure:
            'The game did not take that change. It may have changed meanwhile.');
    return GameSettings.fromJson(j);
  }

  @override
  Future<PlayerSettings?> playerSettings({String? game}) async {
    final only = game == null ? '' : '&game=${Uri.encodeQueryComponent(game)}';
    try {
      return PlayerSettings.fromJson(
          await api.request('GET', '/api/player-settings?$_query$only'));
    } on ApiError catch (e) {
      // Hosts from before this feature, and phones not in the room.
      if (e.status == 404 || e.status == 403 || e.status == 405) return null;
      rethrow;
    }
  }

  @override
  Future<PlayerSettings?> setPlayerSetting(
          String game, String key, Object value) async =>
      PlayerSettings.fromJson(await api.request('POST', '/api/player-settings',
          body: {'profile': profile, 'game': game, 'key': key, 'value': value},
          failure: 'The game did not take that change.'));

  @override
  Future<List<ActivityEntry>> activity() async {
    try {
      return ActivityEntry.listFromJson(
          await api.request('GET', '/api/activity?$_query'));
    } on ApiError catch (e) {
      // Hosts from before the room log.
      if (e.status == 404 || e.status == 405) return const [];
      rethrow;
    }
  }

  @override
  Future<GameActions?> actions() async {
    try {
      return GameActions.fromJson(
          await api.request('GET', '/api/actions?$_query'));
    } on ApiError catch (e) {
      // Hosts from before game buttons, and phones not in the room.
      if (e.status == 404 || e.status == 403 || e.status == 405) return null;
      rethrow;
    }
  }

  @override
  Future<void> triggerAction(String game, String key) =>
      api.request('POST', '/api/actions',
          body: {'profile': profile, 'game': game, 'key': key},
          failure: 'The game did not take that. It may have moved on.');
}

/// An online room joined by code. The website relays to the GameNight
/// computer, which reports its games and settings every few seconds.
class CloudRoomControls implements RoomControls {
  final CloudApi cloud;
  final Duration confirmationTimeout;
  @override
  final Object target;
  CloudRoomControls(this.cloud,
      {String? roomCode,
      this.confirmationTimeout = const Duration(seconds: 20)})
      : target = (cloud, cloud.roomIdentity, roomCode);

  static String _requestId() {
    final r = Random.secure();
    final b = List.generate(16, (_) => r.nextInt(256));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    final h = b.map((x) => x.toRadixString(16).padLeft(2, '0')).join();
    return '${h.substring(0, 8)}-${h.substring(8, 12)}-${h.substring(12, 16)}-'
        '${h.substring(16, 20)}-${h.substring(20)}';
  }

  Future<Map?> _discovery() async {
    final room = await cloud.roomStatus();
    if (!room.connected) return null;
    final d = room.raw['discovery'];
    return d is Map ? d : null;
  }

  @override
  Future<PlaylistView> playlist() async {
    final d = await _discovery();
    if (d == null || d['playlist'] is! Map) {
      throw const ApiError('The room playlist is not available yet.');
    }
    return PlaylistView(Map<String, dynamic>.from(d));
  }

  Future<PlaylistView> _editPlaylist(
      PlaylistView view, Map<String, Object> edit) async {
    final id = _requestId();
    final desired = view.entries.map((e) => e.raw).toList();
    final entry = desired.removeAt(edit['from'] as int);
    if (edit['remove'] != true) desired.insert(edit['to'] as int, entry);
    await cloud.request('POST', '/v1/rooms/next', body: {
      'request_id': id,
      'edit': {'expected': view.snapshot, ...edit},
    }, errors: {
      409: 'Playlist changed. Refresh and try again.',
      503: 'The Splitscreen Club computer is not answering.'
    });
    for (var i = 0; i < 8; i++) {
      await Future<void>.delayed(const Duration(seconds: 1));
      final next = await playlist();
      if (jsonEncode(next.entries.map((e) => e.raw).toList()) ==
          jsonEncode(desired)) {
        return next;
      }
    }
    throw const ApiError(
        'The room has not confirmed the playlist change. Check the queue before retrying.');
  }

  @override
  Future<PlaylistView> movePlaylistEntry(PlaylistView view, int from, int to) =>
      _editPlaylist(view, {'from': from, 'to': to});
  @override
  Future<PlaylistView> removePlaylistEntry(PlaylistView view, int index) =>
      _editPlaylist(view, {'from': index, 'remove': true});

  @override
  Future<List<HostGame>> games() async {
    final list = (await _discovery())?['games'];
    return [
      if (list is List)
        for (final g in list)
          if (HostGame.fromJson(g) case final game?) game
    ];
  }

  /// Online rooms queue by asking the host to play the game next.
  @override
  Future<void> addToQueue(String game) => playNext(game);

  @override
  Future<void> playNext(String game, {bool start = false}) =>
      cloud.request('POST', '/v1/rooms/next', body: {
        'game': game,
        'request_id': _requestId(),
        if (start) 'start': true,
      }, errors: {
        503:
            'The Splitscreen Club computer is not answering. Try again in a moment.',
        403: 'Join the room first.',
        409: 'The Splitscreen Club computer cannot play that game right now.',
      });

  /// Online rooms only report the settings of the game on screen.
  @override
  Future<GameSettings?> settings({String? game}) async {
    if (cloud.guestToken != null) return null;
    final current = GameSettings.fromJson((await _discovery())?['controls']);
    return game == null || current?.game == game ? current : null;
  }

  @override
  Future<GameSettings?> applySettings(GameSettings current,
      {Map<String, Object> values = const {},
      SettingsAction action = SettingsAction.set}) async {
    final elapsed = Stopwatch()..start();
    const unconfirmed = ApiError(
        'The host has not confirmed this change yet. It may still arrive. Check the settings before retrying.');
    Future<dynamic> request(String method, String path,
        {Object? body, Map<int, String> errors = const {}}) async {
      final remaining = confirmationTimeout - elapsed.elapsed;
      if (remaining <= Duration.zero) throw unconfirmed;
      try {
        return await cloud
            .request(method, path, body: body, errors: errors)
            .timeout(remaining);
      } on TimeoutException {
        throw unconfirmed;
      }
    }

    final id = _requestId();
    await request('POST', '/v1/rooms/agent/control', body: {
      'request_id': id,
      'game': current.game,
      'command': {
        'action': action.name,
        'instance': current.instance,
        'expected_revision': current.revision,
        'values': values,
      },
    }, errors: {
      403: 'In an online room, only the main player can change settings.',
      409: 'The game changed meanwhile. Look again and retry.',
      400: 'The game does not take that change.',
    });
    // A revision change can belong to another phone. Confirm this request's
    // receipt, including rejection, instead of treating any change as success.
    for (var i = 0; i < 17; i++) {
      if (i > 0) {
        await Future<void>.delayed(const Duration(milliseconds: 500));
      }
      final status = await request('GET', '/v1/rooms/agent');
      final next =
          GameSettings.fromJson(status is Map ? status['controls'] : null);
      if (next == null ||
          next.game != current.game ||
          next.instance != current.instance) {
        throw const ApiError(
            'The game changed. These settings were not carried over.', 409);
      }
      final requests = status is Map && status['requests'] is List
          ? status['requests'] as List
          : const [];
      for (final receipt in requests) {
        if (receipt is! Map || receipt['id'] != id) continue;
        if (receipt['state'] == 'failed' ||
            receipt['state'] == 'reconciliation_needed') {
          throw ApiError(receipt['result'] is String
              ? receipt['result'] as String
              : 'The game did not accept that change.');
        }
        if (receipt['state'] == 'complete') {
          if (action == SettingsAction.set &&
              values.entries.any((entry) => !next.settings
                  .any((s) => s.key == entry.key && s.value == entry.value))) {
            throw const ApiError(
                'Settings changed on another device. Review them before retrying.',
                409);
          }
          return next;
        }
      }
    }
    throw unconfirmed;
  }

  @override
  Future<List<ActivityEntry>> activity() async => ActivityEntry.listFromJson(
      await cloud.request('GET', '/v1/rooms/activity',
          errors: {403: 'Join the room first.'}));

  // Online rooms do not relay game buttons yet.
  @override
  Future<GameActions?> actions() async => null;

  @override
  Future<void> triggerAction(String game, String key) async =>
      throw const ApiError('Online rooms cannot do that yet.', 409);

  @override
  Future<List<TableMod>?> mods(String game) async {
    if (cloud.guestToken != null) return null;
    try {
      final j = await cloud.request(
          'GET', '/v1/rooms/mods?game=${Uri.encodeQueryComponent(game)}');
      final list = j is Map && j['mods'] is List ? j['mods'] as List : const [];
      return [
        for (final m in list)
          if (TableMod.fromJson(m) case final mod?) mod
      ];
    } on ApiError catch (e) {
      // Clouds from before mods.
      if (e.status == 404 || e.status == 405) return null;
      rethrow;
    }
  }

  @override
  Future<void> switchMod(String game, TableMod mod, bool on) =>
      cloud.request('POST', '/v1/rooms/mods', body: {
        'game': game,
        'id': mod.id,
        if (mod.seat != null) 'seat': mod.seat,
        'on': on,
      }, errors: {
        403: 'Join the room first.',
        404: 'That mod is gone.',
        409: 'Its maker is no longer at the table, or too many mods are on.',
      });

  // Online rooms do not relay players' own settings yet.
  @override
  Future<PlayerSettings?> playerSettings({String? game}) async => null;

  @override
  Future<PlayerSettings?> setPlayerSetting(
          String game, String key, Object value) async =>
      null;
}

/// The controls for the room this phone is playing in, if it is in one.
/// Where a phone switches mods: the cloud knows the table, also when this
/// phone talks to the room's computer over the Wi-Fi (as long as it is signed
/// in, so the cloud knows its seat). Null: no table to switch at.
RoomControls? modControlsFor(AppState state) {
  final room = roomControlsFor(state);
  if (room is CloudRoomControls) return room;
  if (room != null && state.signedIn) return CloudRoomControls(state.cloud);
  return null;
}

RoomControls? roomControlsFor(AppState state) {
  if (state.inHostedRoom && (state.hostedRoom?.connected ?? false)) {
    return CloudRoomControls(state.cloud, roomCode: state.hostedRoom?.code);
  }
  final api = state.api;
  if (api == null || !(state.session?.linked ?? false)) return null;
  return LocalRoomControls(api, state.profileId);
}
