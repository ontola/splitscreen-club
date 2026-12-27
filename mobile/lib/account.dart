// A GameNight account on splitscreen.club: email sign-in, the saved
// player (name, skin, faces) and hosted rooms joined by room code.
//
// The website signs in with cookies; the app does the same exchange by hand
// and then uses the session as a bearer token, which the server accepts
// without the browser's CSRF header.
import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/foundation.dart' show kIsWeb;
import 'package:http/http.dart' as http;

import 'api.dart' show ApiError;
import 'catalog.dart' show CatalogGame;
import 'link.dart';
import 'diagnostics.dart';

class Account {
  final String id;
  final String? displayName;

  /// The verified email this account signs in with.
  final String? email;

  /// May use the AI Assistant; it is invite-only for now.
  final bool assistant;

  /// `preferences` as the cloud stores them (version, personalization,
  /// weights); sent back whole when one field changes.
  final Map<String, dynamic> preferences;
  const Account(
      {required this.id,
      this.displayName,
      this.email,
      this.assistant = false,
      this.preferences = const {}});

  /// Personal recommendations: play history is used to suggest games.
  /// On unless the player turned it off.
  bool get recommendations => preferences['personalization'] != false;

  static Account fromJson(Map<String, dynamic> j) => Account(
      id: j['id'] as String,
      displayName: (j['profile'] as Map?)?['display_name'] as String?,
      email: j['email'] as String?,
      assistant: j['assistant'] == true,
      preferences: Map<String, dynamic>.from(j['preferences'] as Map? ?? {}));
}

/// `GET /v1/me/studio`: the saved player and every face, in the studio's
/// backup format (the same one the app exports).
class StudioDocument {
  final int revision;
  final String? displayName;
  final String? skinColor;
  final String? preferredColor;
  final Map<String, dynamic>? workspace;
  const StudioDocument(
      {required this.revision,
      this.displayName,
      this.skinColor,
      this.preferredColor,
      this.workspace});

  static StudioDocument fromJson(Map<String, dynamic> j) {
    final profile = j['profile'] as Map?;
    return StudioDocument(
        revision: (j['revision'] as num?)?.toInt() ?? 0,
        displayName: profile?['display_name'] as String?,
        skinColor: profile?['skin_color'] as String?,
        preferredColor: profile?['preferred_color'] as String?,
        workspace: j['workspace'] as Map<String, dynamic>?);
  }
}

/// A bug reported at the table: the host sent a screenshot, the phones
/// seated there are asked what went wrong.
/// An open beta this table just played (`beta_feedback` in room status):
/// its maker asks everyone seated how it was.
class TableBeta {
  final String game;
  final String title;
  final String version;
  const TableBeta(
      {required this.game, required this.title, required this.version});
  String get key => '$game@$version';
}

class TableBug {
  final String id;
  final String? game;
  final String? title;
  const TableBug({required this.id, this.game, this.title});
}

/// `GET /v1/rooms/status` for a hosted room.
class HostedRoom {
  /// `none`, `waiting` (walk to your door in the lobby) or `connected`.
  final String status;
  final String? code;
  final int players;
  final bool remembered;
  final bool mainPlayer;
  final bool fresh;
  final String? current;
  final String? next;
  final int? expires;
  final Map<String, dynamic> raw;

  HostedRoom(this.raw)
      : status = raw['status'] as String? ?? 'none',
        code = raw['room_code'] as String?,
        players = (raw['players'] as num?)?.toInt() ?? 0,
        remembered = raw['remembered'] == true,
        mainPlayer = raw['main_player'] == true,
        fresh = raw['fresh'] == true,
        current = (raw['discovery'] as Map?)?['current'] as String?,
        next = (raw['discovery'] as Map?)?['next'] as String?,
        expires = (raw['expires'] as num?)?.toInt();

  String? get currentTitle {
    if (current == null) return null;
    final discovery = raw['discovery'];
    if (discovery is Map) {
      final entries = (discovery['playlist'] as Map?)?['entries'];
      if (entries is List) {
        for (final entry in entries) {
          if (entry is Map &&
              entry['game'] == current &&
              entry['title'] is String) {
            return entry['title'] as String;
          }
        }
      }
    }
    return current;
  }

  bool get connected => status == 'connected';
  bool get waiting => status == 'waiting';
  bool get choosingPlayer => status == 'choose_player';

  /// A free player on the TV this phone can take: a guest choosing, or a
  /// signed-in phone waiting at its door.
  bool get canChoosePlayer =>
      (choosingPlayer || waiting) &&
      seats.any((seat) => seat['available'] == true);
  bool get guest => raw['guest'] == true;

  /// Asked to play on this phone; the GameNight PC is adding the player.
  bool get phoneSeat => raw['phone_seat'] == true;
  List<Map<String, dynamic>> get seats => (raw['seats'] as List? ?? [])
      .whereType<Map>()
      .map((v) => Map<String, dynamic>.from(v))
      .toList();
  bool get none => !connected && !waiting && !choosingPlayer;

  /// A bug reported at the table (Back+Y or F4 on the host) that this phone
  /// has not described yet.
  TableBug? get bug {
    final bug = raw['bug_report'];
    if (bug is! Map || bug['id'] is! String) return null;
    return TableBug(
        id: bug['id'] as String,
        game: bug['game'] as String?,
        title: bug['title'] as String?);
  }

  /// An open beta this table just played that this phone has not answered.
  TableBeta? get beta {
    final beta = raw['beta_feedback'];
    if (beta is! Map || beta['game'] is! String) return null;
    return TableBeta(
        game: beta['game'] as String,
        title: beta['title'] as String? ?? beta['game'] as String,
        version: beta['version'] as String? ?? '');
  }
}

/// `GET /v1/pairing/<ticket>`: what a hosted lobby QR would connect.
class PairingPreview {
  final int seat;
  final bool remembered;
  final bool mainAvailable;
  PairingPreview(Map<String, dynamic> j)
      : seat = (j['seat'] as num?)?.toInt() ?? 0,
        remembered = j['remembered'] == true,
        mainAvailable = j['main_available'] == true;
}

class SignedOut extends ApiError {
  const SignedOut() : super('Your sign-in expired. Sign in again.');
}

class GuestRoomExpired extends ApiError {
  const GuestRoomExpired()
      : super('Your room connection expired. Scan the QR on the TV again.');
}

class CloudApi {
  final Uri base;
  final http.Client _client;
  String? token;
  String? guestToken;
  bool get hasRoomSession => token != null || guestToken != null;
  Object get roomIdentity => (token, guestToken);
  final bool browserCookies;
  String? _browserCsrf;
  // Local state only. HttpOnly cookies, never these markers, authenticate web.
  static const _browserSession = 'browser-cookie-session';
  static const _browserBinding = 'browser-cookie-binding';

  /// Ties an emailed code to this phone, like the website's browser cookie.
  String? emailBinding;

  /// The site sign-in requests must come from; only differs in tests.
  final String origin;

  CloudApi(
      {Uri? base,
      http.Client? client,
      this.token,
      String? origin,
      this.browserCookies = kIsWeb})
      : base = base ?? Uri.parse(apiOrigin),
        origin = origin ?? (base ?? Uri.parse(apiOrigin)).origin,
        _client = client ?? http.Client();

  static const _timeout = Duration(seconds: 15);

  bool get signedIn => token != null;

  void close() => _client.close();

  Future<http.Response> _raw(String method, String path,
      {Object? body, Map<String, String> headers = const {}}) async {
    final guestPath = path == '/v1/rooms/guest' ||
        path == '/v1/rooms/status' ||
        path.split('?').first == '/v1/rooms/companion' ||
        path == '/v1/rooms/next' ||
        path == '/v1/rooms/phone-seat' ||
        path.startsWith('/v1/rooms/bug-report') ||
        path == '/v1/rooms/beta-feedback' ||
        path.startsWith('/v1/rooms/guest/');
    final usesGuest = guestToken != null && guestPath;
    final cookieMutation = browserCookies &&
        !(usesGuest && path != '/v1/rooms/guest/upgrade') &&
        path != '/v1/rooms/guest' &&
        !path.startsWith('/auth/email/') &&
        !const ['GET', 'HEAD', 'OPTIONS'].contains(method);
    if (cookieMutation && _browserCsrf == null) {
      final session = await _raw('GET', '/auth/session');
      if (session.statusCode == 401) {
        token = null;
        throw const SignedOut();
      }
      final data = session.statusCode == 200 ? jsonDecode(session.body) : null;
      if (data is! Map ||
          data['csrf'] is! String ||
          (data['csrf'] as String).isEmpty) {
        throw const ApiError('Could not confirm your sign-in. Try again.');
      }
      _browserCsrf = data['csrf'] as String;
    }
    // A path may carry a query (`/v1/rooms/mods?game=x`): keep it a query.
    final target = Uri.parse(path);
    final request = http.Request(
        method,
        base.replace(
            path: target.path, query: target.hasQuery ? target.query : null));
    request.headers.addAll({
      'Content-Type': 'application/json',
      'Accept': 'application/json',
      // Sign-in only answers requests from its own site.
      if (!browserCookies) 'Origin': origin,
      if (!browserCookies &&
          token != null &&
          (!usesGuest || path == '/v1/rooms/guest/upgrade'))
        'Authorization': 'Bearer $token',
      if (usesGuest) 'X-GameNight-Room-Token': guestToken!,
      if (cookieMutation) 'X-GameNight-CSRF': _browserCsrf!,
      ...headers,
    });
    if (body != null) request.body = jsonEncode(body);
    try {
      final response = await http.Response.fromStream(
          await _client.send(request).timeout(_timeout));
      if (browserCookies &&
          (response.statusCode == 401 || response.statusCode == 403)) {
        _browserCsrf = null;
      }
      if (response.statusCode >= 500) {
        Diagnostics.failure('Cloud $method ${Diagnostics.route(target.path)} '
            'failed (HTTP ${response.statusCode})');
      }
      return response;
    } on TimeoutException {
      Diagnostics.failure(
          'Cloud $method ${Diagnostics.route(target.path)} timed out');
      throw const ApiError(
          'Splitscreen Club online did not answer. Check your internet.');
    } catch (_) {
      Diagnostics.failure(
          'Cloud $method ${Diagnostics.route(target.path)} connection failed');
      throw const ApiError(
          'Could not reach Splitscreen Club online. Check your internet.');
    }
  }

  Future<dynamic> _send(String method, String path,
      {Object? body, Map<int, String> errors = const {}}) async {
    final response = await _raw(method, path, body: body);
    final status = response.statusCode;
    if (status == 401 &&
        guestToken != null &&
        (path == '/v1/rooms/status' ||
            path.split('?').first == '/v1/rooms/companion' ||
            path == '/v1/rooms/next' ||
            path.startsWith('/v1/rooms/guest/')) &&
        path != '/v1/rooms/guest/upgrade') {
      guestToken = null;
      throw const GuestRoomExpired();
    }
    if (status == 401 && token != null) {
      token = null;
      throw const SignedOut();
    }
    if (status >= 200 && status < 300) {
      return status == 204 || response.body.isEmpty
          ? null
          : jsonDecode(response.body);
    }
    if (errors.containsKey(status)) throw ApiError(errors[status]!, status);
    if (status == 429) {
      throw const ApiError(
          'Too many attempts. Wait a minute and try again.', 429);
    }
    throw ApiError(
        'Splitscreen Club online answered $status. Try again.', status);
  }

  static String? cookie(http.Response response, String name) {
    final header = response.headers['set-cookie'];
    if (header == null) return null;
    final match = RegExp('(?:^|[,;]\\s*)$name=([^;,]*)').firstMatch(header);
    final value = match?.group(1);
    return value == null || value.isEmpty ? null : value;
  }

  // ---- Sign-in ---------------------------------------------------------

  /// Cookie-authenticated requests made outside CloudApi (such as feedback).
  /// Refresh on every call so another tab's sign-in cannot leave a stale CSRF.
  Future<Map<String, String>> browserMutationHeaders() async {
    if (!browserCookies) return {};
    final response = await _raw('GET', '/auth/session');
    if (response.statusCode == 401) return {};
    final data = response.statusCode == 200 ? jsonDecode(response.body) : null;
    if (data is! Map ||
        data['csrf'] is! String ||
        (data['csrf'] as String).isEmpty) {
      throw const ApiError('Could not confirm your sign-in. Try again.');
    }
    _browserCsrf = data['csrf'] as String;
    return {'X-GameNight-CSRF': _browserCsrf!};
  }

  /// Recognize email-link sign-in and existing sessions in this browser.
  /// A local marker is never proof of a session; the server checks its cookie.
  Future<bool> restoreBrowserSession() async {
    if (!browserCookies) return signedIn;
    final response = await _raw('GET', '/auth/session');
    if (response.statusCode == 401) {
      token = null;
      _browserCsrf = null;
      return false;
    }
    final data = response.statusCode == 200 ? jsonDecode(response.body) : null;
    if (data is! Map ||
        data['csrf'] is! String ||
        (data['csrf'] as String).isEmpty) {
      throw const ApiError('Could not confirm your sign-in. Try again.');
    }
    token = _browserSession;
    _browserCsrf = data['csrf'] as String;
    emailBinding = null;
    return true;
  }

  /// Emails a 6-digit code (and a link) to [email].
  Future<void> requestCode(String email, {String? returnTo}) async {
    final response = await _raw('POST', '/auth/email/request', body: {
      'email': email.trim(),
      'client': browserCookies ? 'browser' : 'app',
      'code_digits': 6,
      if (browserCookies) 'return_to': returnTo ?? '/app/'
    });
    switch (response.statusCode) {
      case 204:
        emailBinding =
            browserCookies ? _browserBinding : cookie(response, 'gn_email');
        if (emailBinding == null) {
          throw const ApiError('Sign-in is not available right now.');
        }
        return;
      case 400:
        throw const ApiError('That does not look like an email address.');
      case 429:
        throw const ApiError(
            'Too many codes asked for. Wait a minute and try again.');
      case 404:
      case 405:
        throw const ApiError('Email sign-in is not available right now.');
      default:
        throw const ApiError('Could not send the email. Try again.');
    }
  }

  /// Trades the emailed code for a session.
  Future<void> verifyCode(String code) async {
    final binding = emailBinding;
    if (binding == null) throw const ApiError('Ask for a new code first.');
    final response = await _raw('POST', '/auth/email/verify',
        body: {'code': code.trim()},
        headers: {if (!browserCookies) 'Cookie': 'gn_email=$binding'});
    switch (response.statusCode) {
      case 204:
        final session =
            browserCookies ? _browserSession : cookie(response, 'gn_session');
        if (session == null) throw const ApiError('Sign-in failed. Try again.');
        token = session;
        _browserCsrf = null;
        emailBinding = null;
        return;
      case 400:
        throw const ApiError('The code has 6 digits.');
      case 401:
        throw const ApiError(
            'That code is wrong or expired. Check it, or ask for a new one.');
      default:
        throw const ApiError('Sign-in failed. Try again.');
    }
  }

  /// The games this account develops, as catalog entries from the developer
  /// portal, reviewed or not, and whether it also reviews other makers'
  /// games. Empty when signed out.
  Future<({List<CatalogGame> games, bool staff})> developerGames() async {
    if (!signedIn) return (games: const <CatalogGame>[], staff: false);
    final data = await _send('GET', '/v1/developer/games');
    final games = data is Map ? data['games'] : null;
    return (
      staff: data is Map && data['staff'] == true,
      games: [
        if (games is List)
          for (final game in games)
            if (game is Map && game['id'] is String)
              if (CatalogGame.fromJson({
                if (game['metadata'] is Map) ...game['metadata'] as Map,
                'id': game['id'],
                if (game['metadata'] is! Map ||
                    game['metadata']['title'] is! String)
                  'title': game['id'],
                'unreviewed': game['approved'] != true,
              })
                  case final entry?)
                entry
      ],
    );
  }

  /// Staff: games of other makers that wait for a decision.
  Future<List<SubmittedGame>> submittedGames() async {
    final data = await _send('GET', '/v1/staff/games');
    final waiting = data is Map ? data['waiting'] : null;
    return [
      if (waiting is List)
        for (final game in waiting)
          if (SubmittedGame.fromJson(game) case final entry?) entry
    ];
  }

  /// Staff: "test" brings the game to this player's table, "publish" puts
  /// it in the store (true when it is live now, false when it waits for the
  /// malware scan) and "return" sends it back with [note].
  Future<bool> reviewGame(SubmittedGame game, String action,
      {String note = ''}) async {
    final data = await _send(
        'POST', '/v1/staff/games/${Uri.encodeComponent(game.id)}',
        body: {
          'action': action,
          if (note.isNotEmpty) 'note': note,
          if (action == 'publish') 'builds': game.builds,
        });
    return data is Map && data['state'] == 'live';
  }

  /// A one-time link that opens [path] on the website already signed in as
  /// this account, so the browser does not ask for another email code.
  /// Null when there is nothing to hand over (signed out, or the web app,
  /// which shares the website's cookies already).
  Future<Uri?> webHandoff(String path) async {
    if (browserCookies || token == null) return null;
    final data =
        await _send('POST', '/v1/me/web-handoff', body: {'return_to': path});
    final url = data is Map ? data['url'] : null;
    if (url is! String) return null;
    final uri = Uri.parse(url);
    return uri.origin == base.origin ? uri : null;
  }

  Future<void> signOut() async {
    try {
      if (token != null) await _send('DELETE', '/v1/session');
    } on ApiError {
      // Forgetting the token signs this phone out either way.
    }
    token = null;
    _browserCsrf = null;
  }

  // ---- Saved player ----------------------------------------------------

  Future<Map<String, int>> gameRatings() async {
    final data = await _send('GET', '/v1/me/game-ratings') as Map;
    return data
        .map((key, value) => MapEntry(key as String, (value as num).toInt()));
  }

  /// Thumbs up and down per game, for everyone to see.
  Future<Map<String, ({int up, int down})>> ratingTotals() async {
    final data = await _send('GET', '/v1/game-ratings');
    if (data is! Map) return const {};
    return {
      for (final MapEntry(:key, :value) in data.entries)
        if (key is String && value is Map)
          key: (
            up: (value['up'] as num? ?? 0).toInt(),
            down: (value['down'] as num? ?? 0).toInt()
          )
    };
  }

  /// Every game this account has played at a table; only those take votes.
  Future<Set<String>> playedGames() async {
    final data = await _send('GET', '/v1/me/played-games');
    return {if (data is List) ...data.whereType<String>()};
  }

  /// When this account last played each game, in epoch seconds.
  Future<Map<String, int>> lastPlayed() async {
    final Object? data;
    try {
      data = await _send('GET', '/v1/me/last-played');
    } on ApiError {
      // A server without play dates yet: recent history, undated.
      return {for (final game in (await playHistory()).games) game: 0};
    }
    if (data is! Map) return const {};
    return {
      for (final MapEntry(:key, :value) in data.entries)
        if (key is String && value is num) key: value.toInt()
    };
  }

  /// Games this account wants to play next, oldest wish first.
  Future<List<String>> wantToPlay() async {
    final data = await _send('GET', '/v1/me/want-to-play');
    return [if (data is List) ...data.whereType<String>()];
  }

  Future<void> setWantToPlay(String game, bool want) =>
      _send('PUT', '/v1/me/want-to-play', body: {'game': game, 'want': want});

  /// 1 up, -1 down, 0 takes the vote back.
  Future<void> rateGame(String game, int rating) =>
      _send('PUT', '/v1/me/game-ratings',
          body: {'game': game, 'rating': rating},
          errors: {403: 'Play this game first, then vote.'});

  Future<({Set<String> games, int days})> playHistory() async {
    final data = await _send('GET', '/v1/me/play-profile') as Map;
    return (
      games: {
        for (final entry in data['games'] as List)
          if ((entry['active_ms'] as num) > 0 ||
              (entry['rounds_reported'] as num) > 0)
            entry['game'] as String
      },
      days: (data['window_days'] as num).toInt()
    );
  }

  Future<Account> me() async => Account.fromJson(await _send('GET', '/v1/me'));

  /// Emails a code to [email]; answers what ties that code to this account.
  Future<String> requestEmailChange(String email) async {
    final data = await _send('POST', '/v1/me/email', body: {
      'email': email.trim()
    }, errors: const {
      400: 'That does not look like an email address.',
      409: 'Another Splitscreen Club account already uses this email.',
      422: 'This is already your email.',
      502: 'Could not send the email. Try again.',
    }) as Map;
    return data['request'] as String;
  }

  /// Moves the account to the new email; answers that email.
  Future<String> verifyEmailChange(String request, String code) async {
    final data = await _send('POST', '/v1/me/email/verify', body: {
      'request': request,
      'code': code.trim()
    }, errors: const {
      400: 'Enter the 6-digit code from the email.',
      403: 'That code is wrong or has expired.',
      409: 'Another Splitscreen Club account already uses this email.',
    }) as Map;
    return data['email'] as String;
  }

  /// Turns personal recommendations on or off. Off also forgets the play
  /// history behind them.
  Future<void> setRecommendations(Map<String, dynamic> preferences, bool on) =>
      _send('PUT', '/v1/me/preferences', body: {
        'version': 1,
        'weights': List.filled(8, 0.0),
        ...preferences,
        'personalization': on,
      });

  /// Deletes the account and everything saved to it.
  Future<void> deleteAccount() => _send('DELETE', '/v1/me', errors: const {
        409:
            'Your games are still in the Splitscreen Club store. Withdraw them in the developer portal first, then delete your account.'
      });

  Future<StudioDocument> studio() async =>
      StudioDocument.fromJson(await _send('GET', '/v1/me/studio'));

  /// Saves the player and all faces. Answers the new revision; null when
  /// another device saved first.
  Future<StudioDocument?> saveStudio(
      {required int revision,
      required String displayName,
      required String skinColor,
      String? preferredColor,
      required String avatar,
      required Map<String, dynamic> workspace}) async {
    final response = await _raw('PUT', '/v1/me/studio', body: {
      'revision': revision,
      'profile': {
        'display_name': displayName,
        'skin_color': skinColor,
        if (preferredColor != null) 'preferred_color': preferredColor,
        'avatar': avatar
      },
      'workspace': workspace,
    });
    switch (response.statusCode) {
      case 200:
        return StudioDocument.fromJson(
            jsonDecode(response.body) as Map<String, dynamic>);
      case 409:
        return null;
      case 401:
        token = null;
        throw const SignedOut();
      case 422:
      case 400:
        throw const ApiError(
            'Splitscreen Club online did not accept this player. Check the name.');
      default:
        throw const ApiError(
            'Not synced to your account. Your player is kept on this phone.');
    }
  }

  // ---- Hosted rooms ----------------------------------------------------

  Future<HostedRoom> joinGuest(
      {String? code,
      String? ticket,
      required Map<String, dynamic> profile}) async {
    final response = await _send('POST', '/v1/rooms/guest', body: {
      if (code != null) 'code': code,
      if (ticket != null) 'ticket': ticket,
      'profile': profile,
    }, errors: {
      404: 'No room with that code. Check the code on the TV.',
      410: 'This QR expired. Scan the QR on the TV again.',
      409: 'That player is already connected. Scan another player’s QR.',
    });
    if (response is! Map ||
        response['token'] is! String ||
        (response['token'] as String).isEmpty ||
        response['status'] is! Map) {
      throw const ApiError('Could not join the room. Try scanning again.');
    }
    guestToken = response['token'] as String;
    return HostedRoom(Map<String, dynamic>.from(response['status'] as Map));
  }

  Future<void> updateGuestProfile(Map<String, dynamic> profile) async {
    await _send('PUT', '/v1/rooms/guest/profile', body: profile);
  }

  /// Guests and signed-in phones both take a free player here.
  Future<void> chooseGuestSeat(Map<String, dynamic> seat) async {
    await _send('POST', '/v1/rooms/guest/seat', body: {
      'index': seat['index'],
      'player': seat['player'],
      'revision': seat['revision'],
    }, errors: {
      409: 'That player was just taken. Choose another player.',
      410: 'The players have changed. Choose your player again.'
    });
  }

  Future<void> upgradeGuest() async {
    if (guestToken == null) return;
    await _send('POST', '/v1/rooms/guest/upgrade', body: {}, errors: {
      409:
          'Your account already has a player in this room. Your guest game is still connected.',
      410: 'Your guest connection expired. Scan the QR on the TV again.',
    });
    guestToken = null;
  }

  Future<void> leaveGuest() async {
    if (guestToken == null) return;
    await _send('POST', '/v1/rooms/guest/leave', body: {});
    guestToken = null;
  }

  /// Already seated in that room counts as joined: the room tab shows it.
  Future<void> joinRoom(String code, {bool remember = false}) async {
    const seated = 'You are already in this room.';
    try {
      await _send('POST', '/v1/rooms/join', body: {
        'code': code,
        if (remember) 'remember': true
      }, errors: {
        404: 'No room with that code. Check the code on the TV.',
        409: seated,
      });
    } on ApiError catch (e) {
      if (e.message != seated) rethrow;
    }
  }

  Future<HostedRoom> roomStatus() async => HostedRoom(
      await _send('GET', '/v1/rooms/status') as Map<String, dynamic>);

  Future<void> cancelPickup() => _send('POST', '/v1/rooms/cancel', body: {});

  /// Play on this phone alone. The GameNight PC adds the player on its next
  /// check-in; older GameNight PCs keep the phone waiting.
  Future<void> phoneSeat() => _send('POST', '/v1/rooms/phone-seat',
      body: {}, errors: {410: 'You are no longer waiting in this room.'});

  Future<void> leaveRoom() => _send('POST', '/v1/pairing/unlink', body: {});

  Future<void> remember(String code, bool remember) =>
      _send('POST', '/v1/rooms/remember',
          body: {'code': code, 'remember': remember});

  Future<void> mainPlayer(String code, bool enabled) =>
      _send('POST', '/v1/rooms/main-player',
          body: {'code': code, 'enabled': enabled});

  /// Other room calls, for the Game tab's controls.
  /// The screenshot of the bug reported at this phone's table, if any.
  Future<Uint8List?> bugScreenshot() async {
    final response = await _raw('GET', '/v1/rooms/bug-report/screenshot',
        headers: const {'Accept': 'image/*'});
    final type = response.headers['content-type'] ?? '';
    return response.statusCode == 200 && type.startsWith('image/')
        ? response.bodyBytes
        : null;
  }

  /// Add this phone's words to the bug reported at its table. Empty text
  /// says "not now": the phone is not asked again.
  Future<void> describeBug(String id, String text) =>
      _send('POST', '/v1/rooms/bug-report', body: {
        'id': id,
        'text': text
      }, errors: const {
        403: 'This bug report has closed. Send it as feedback instead.'
      });

  /// How the table's open beta was: `rating` 1 (good), -1 (not good) or 0,
  /// and a few words. 0 with no words: "not now".
  Future<void> answerBeta(TableBeta beta, int rating, String text) =>
      _send('POST', '/v1/rooms/beta-feedback', body: {
        'game': beta.game,
        'version': beta.version,
        'rating': rating,
        'text': text
      }, errors: const {
        403: 'This beta question has closed.'
      });

  Future<dynamic> request(String method, String path,
          {Object? body, Map<int, String> errors = const {}}) =>
      _send(method, path, body: body, errors: errors);

  Future<PairingPreview> pairing(String ticket) async => PairingPreview(
      await _send('GET', '/v1/pairing/${Uri.encodeComponent(ticket)}',
          errors: {404: 'This QR expired. Scan the lobby QR again.'}));

  Future<void> claim(String ticket, {bool remember = false}) =>
      _send('POST', '/v1/pairing/claim', body: {
        'ticket': ticket,
        'remember': remember
      }, errors: {
        410: 'This QR expired. Scan the lobby QR again.',
        404: 'This QR expired. Scan the lobby QR again.',
      });
}

/// A game that waits for a staff decision, as `/v1/staff/games` tells it.
class SubmittedGame {
  final String id;

  /// Its store page, as players will see it.
  final CatalogGame game;

  /// The builds this is about: one per platform.
  final List<String> builds;
  final Set<String> platforms;

  /// The worst scan result of [builds]: "infected", "waiting", "allowed" or
  /// "clean"; [found] names what the scanner saw.
  final String scan;
  final String? found;
  final String? contact, repository, notes;

  const SubmittedGame(
      {required this.id,
      required this.game,
      this.builds = const [],
      this.platforms = const {},
      this.scan = 'waiting',
      this.found,
      this.contact,
      this.repository,
      this.notes});

  static SubmittedGame? fromJson(Object? j) {
    if (j is! Map || j['id'] is! String || j['game'] is! Map) return null;
    final id = j['id'] as String;
    final game = CatalogGame.fromJson(
        {...j['game'] as Map, 'id': id, 'unreviewed': true});
    if (game == null) return null;
    final builds = [
      if (j['builds'] case final List list)
        for (final b in list)
          if (b is Map && b['id'] is String) b
    ];
    final scans = [
      for (final b in builds)
        if (b['scan'] case final Map scan) scan
    ];
    Map? worst;
    for (final state in ['infected', 'waiting', 'allowed', 'clean']) {
      worst ??= scans.where((s) => s['state'] == state).firstOrNull;
    }
    final review = j['review'] is Map ? j['review'] as Map : const {};
    String? text(Object? value) =>
        value is String && value.trim().isNotEmpty ? value.trim() : null;
    return SubmittedGame(
      id: id,
      game: game,
      builds: [for (final b in builds) b['id'] as String],
      platforms: {
        for (final b in builds)
          if (b['platform'] case final String platform) platform
      },
      scan: worst?['state']?.toString() ?? 'waiting',
      found: worst?['state'] == 'infected' ? text(worst?['detail']) : null,
      contact: text(review['contact']),
      repository: text(review['repository']),
      notes: text(review['notes']),
    );
  }
}
