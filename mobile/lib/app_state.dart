// Everything the app remembers and the sync rules around it.
//
// The sync rules follow web/studio.js: every edit saves on its own (no save
// button), the profile goes to the host first, then onto the character this
// phone is bound to. Binding happens through a character QR (`claim`), a seat
// QR (`seat`) or a room-code pickup in the lobby.
import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'account.dart';
import 'api.dart';
import 'avatar.dart';
import 'faces.dart';
import 'link.dart';
import 'room_controls.dart';
import 'push_notifications.dart';
import 'storage/phone_store.dart';

enum SyncState { idle, saving, savedLocally, synced, joined, warning }

class AppState extends ChangeNotifier {
  final SharedPreferences prefs;
  final GameNightApi Function(Uri base) apiFactory;

  /// GameNight online: the account and hosted rooms.
  final CloudApi cloud;
  late final AccountPush push;

  AppState(this.prefs,
      {GameNightApi Function(Uri base)? apiFactory,
      CloudApi? cloud,
      PushDevice? pushDevice})
      : apiFactory = apiFactory ?? ((base) => GameNightApi(base)),
        cloud = cloud ?? CloudApi() {
    push = AccountPush(this.cloud, pushDevice);
    profileId = prefs.getString('profile_id') ?? _newProfileId();
    prefs.setString('profile_id', profileId);
    name = prefs.getString('player_name') ?? randomName();
    // Phones that already played kept their name: do not ask them again.
    if (prefs.getBool('chose_name') == null && joinedRoom) {
      prefs.setBool('chose_name', true);
    }
    skinColor = prefs.getString('skin_color') ?? defaultSkin;
    clothingColor = prefs.getString('clothing_color') ?? '#55a0ff';
    final firstRun = prefs.getString('face') == null;
    face = decodeAvatar(prefs.getString('face')) ?? randomFace();
    // Keep the first random name and face, so a restart is still you.
    prefs.setString('player_name', name);
    prefs.setString('face', encodeAvatar(face));
    _loadArtworks(firstRun: firstRun);
    boundPlayer = prefs.getString('bound_player');
    final host = prefs.getString('host');
    if (host != null) _api = this.apiFactory(Uri.parse(host));
    this.cloud.token = prefs.getString('cloud_token');
    this.cloud.guestToken = prefs.getString('guest_room_token');
    if (this.cloud.guestToken != null) {
      completedRoomInvitation = prefs.getString('guest_room_invitation');
    }
    _restoreEmailBinding();
    accountEmail = prefs.getString('account_email');
    _studioRevision = prefs.getInt('studio_revision') ?? 0;
    inHostedRoom = prefs.getBool('hosted_room') ?? false;
  }

  static String _newProfileId() {
    final rng = Random.secure();
    const chars = 'abcdefghijklmnopqrstuvwxyz0123456789';
    return 'prof_${List.generate(9, (_) => chars[rng.nextInt(chars.length)]).join()}';
  }

  late final String profileId;
  late String name;
  late String skinColor;
  late String clothingColor;
  late Pixels face;

  GameNightApi? _api;
  GameNightApi? get api => _api;
  Uri? get host => _api?.base;

  String? boundPlayer;
  String? claim;
  int? claimSeat;
  int linkRevision = 0;

  SessionInfo? session;
  String? sessionError;

  /// Background checks (the 4 s poll) only show a connection problem once
  /// it lasts: one dropped request, or the first seconds after the app comes
  /// back from the background (the OS cut its sockets), say nothing. A clear
  /// answer from the server (a 4xx) still shows at once.
  int _checkFailures = 0;
  DateTime? _failingSince;
  DateTime? _resumedAt;
  static const checkFailuresBeforeError = 3;
  static const checkErrorAfter = Duration(seconds: 12);
  static const resumeGrace = Duration(seconds: 20);
  @visibleForTesting
  DateTime Function() clock = DateTime.now;

  static bool _transient(ApiError e) {
    final status = e.status;
    return status == null || status == 408 || status == 429 || status >= 500;
  }

  void _checkSucceeded() {
    _checkFailures = 0;
    _failingSince = null;
    sessionError = null;
  }

  /// A background check failed. Shows [e] only when it is a real refusal, or
  /// when checks kept failing for a while and not just after resuming.
  void _checkFailed(ApiError e) {
    if (!_transient(e)) {
      sessionError = e.message;
      return;
    }
    final now = clock();
    _checkFailures++;
    _failingSince ??= now;
    final resumed = _resumedAt;
    final settled = resumed == null || now.difference(resumed) >= resumeGrace;
    if (settled &&
        _checkFailures >= checkFailuresBeforeError &&
        now.difference(_failingSince!) >= checkErrorAfter) {
      sessionError = e.message;
    }
  }

  /// The app came back to the foreground: forget failures from requests the
  /// OS cut while it slept, and check again right away.
  /// Off screen: polls wait, so the room's status checks stay a sign of
  /// life. The cloud lets a profile go once its seat and its phone were both
  /// quiet for half an hour; a phone polling from a pocket kept it forever.
  bool _background = false;

  void backgrounded() => _background = true;

  void resumed() {
    _background = false;
    _resumedAt = clock();
    _checkFailures = 0;
    _failingSince = null;
    if (_poll != null && (_api != null || inHostedRoom)) {
      unawaited(_refreshAll());
    }
  }

  /// What the room gives this phone now: a game's screen or the lobby's pad.
  Companion? _screen;

  /// The play [_screen] belongs to, and since when the room no longer
  /// offers it.
  String? _screenPlay;
  DateTime? _screenGoneAt;
  static const screenGrace = Duration(seconds: 15);

  /// Shows what the hosted room offers. A game's page that is missing while
  /// that same play goes on stays a moment: the host's line to the cloud
  /// dropped, and removing the page would load it again when it is back.
  void _showHostedScreen(Companion? next) {
    final play = currentPlay;
    if (next == null &&
        companion != null &&
        play?.game == companion!.game &&
        play?.key == _screenPlay) {
      final goneAt = _screenGoneAt ??= clock();
      if (clock().difference(goneAt) < screenGrace) return;
    }
    _screen = next;
    _screenPlay = play?.key;
    _screenGoneAt = null;
  }

  @visibleForTesting
  set phoneScreen(Companion? screen) => _screen = screen;

  /// The phone screen of the game being played.
  Companion? get companion => (_screen?.lobby ?? false) ? null : _screen;

  /// The lobby's pad, while the lobby is on the TV and this player has no
  /// controller. It sits under the room page.
  Companion? get roomPad => (_screen?.lobby ?? false) ? _screen : null;

  /// The game on the TV as the room reports it, and a key for this one play
  /// of it. The key outlives a dropped or replaced phone page; an online
  /// room also names the session, so a replay gets a new key.
  ({String game, String key})? get currentPlay {
    if (!inHostedRoom) {
      final game = session?.currentGame;
      return game == null ? null : (game: game, key: game);
    }
    final game = hostedRoom?.current;
    if (game == null) return null;
    final running = (hostedRoom!.raw['discovery'] as Map?)?['session'];
    final id = running is Map && running['game'] == game ? running['id'] : null;
    return (game: game, key: id == null ? game : '$game $id');
  }

  /// The play whose full screen this player left.
  String? _leftFullscreen;

  /// A game's phone page fills the screen from the moment the game starts,
  /// until the player leaves full screen. That lasts for the rest of this
  /// play; the next game opens full screen again.
  bool get companionFullscreen {
    final play = currentPlay;
    return play != null &&
        companion?.url != null &&
        companion?.game == play.game &&
        _leftFullscreen != play.key;
  }

  void setCompanionFullscreen(bool enabled) {
    _leftFullscreen = enabled ? null : currentPlay?.key;
    notifyListeners();
  }

  String? companionError;

  SyncState sync = SyncState.idle;
  String syncMessage = '';

  Timer? _saveTimer;
  Timer? _poll;
  bool _saving = false, _savePending = false;

  // ---- Saved faces ------------------------------------------------------

  final List<Artwork> artworks = [];
  late String currentArtworkId;

  void _loadArtworks({bool firstRun = false}) {
    try {
      final list = jsonDecode(prefs.getString('artworks') ?? '[]') as List;
      artworks.addAll(list.map(Artwork.fromJson).whereType<Artwork>());
    } catch (_) {}
    final current = prefs.getString('current_artwork');
    final match = artworks.where((a) => a.id == current);
    if (match.isNotEmpty) {
      currentArtworkId = match.first.id;
      face = List.of(match.first.data);
    } else {
      // The face from before saved faces existed becomes the first one.
      final art = Artwork(
          id: newArtworkId(),
          name: 'Sketch ${artworks.length + 1}',
          data: List.of(face));
      artworks.add(art);
      currentArtworkId = art.id;
      // A random face nobody drew yet; signing in drops it for the account's.
      if (firstRun && artworks.length == 1) {
        prefs.setString('starter_artwork', art.id);
      }
      _saveArtworks();
    }
  }

  /// Forgets the untouched random face from the first start once the
  /// account brought faces of its own, so it never piles up in the account.
  void _dropStarterFace() {
    final starter = prefs.getString('starter_artwork');
    prefs.remove('starter_artwork');
    if (starter == null || artworks.every((a) => a.id == starter)) return;
    artworks.removeWhere((a) => a.id == starter);
    if (currentArtworkId == starter) {
      selectArtwork(artworks.first.id);
    } else {
      _saveArtworks();
    }
  }

  void _saveArtworks() {
    prefs.setString(
        'artworks', jsonEncode([for (final a in artworks) a.toJson()]));
    prefs.setString('current_artwork', currentArtworkId);
  }

  /// Ever played in a room from this phone.
  bool get joinedRoom => prefs.getBool('joined_room') ?? false;

  /// Ever been the main player of a GameNight PC: your own GameNight.
  bool get hostedOwnRoom => prefs.getBool('hosted_own_room') ?? false;

  void _noteRoom(
      {required bool linked, required bool mainPlayer, String? game}) {
    if (linked && !joinedRoom) prefs.setBool('joined_room', true);
    if (mainPlayer && !hostedOwnRoom) prefs.setBool('hosted_own_room', true);
    final recent = prefs.getStringList('recent_games') ?? const [];
    if (linked && game != null && recent.firstOrNull != game) {
      // Feedback can go to any of these, not only the game playing now.
      prefs.setStringList('recent_games',
          [game, ...recent.where((g) => g != game)].take(8).toList());
    }
  }

  /// False while the face is still the random one from the first start.
  bool get drewFace {
    final starter = prefs.getString('starter_artwork');
    return starter == null || artworks.any((a) => a.id != starter);
  }

  Artwork get currentArtwork =>
      artworks.firstWhere((a) => a.id == currentArtworkId);

  /// Load a saved face into the editor; it becomes your character's face.
  void selectArtwork(String id) {
    final art = artworks.where((a) => a.id == id).firstOrNull;
    if (art == null) return;
    currentArtworkId = id;
    face = List.of(art.data);
    prefs.setString('face', encodeAvatar(face));
    _saveArtworks();
    scheduleSave();
  }

  void newArtwork({Pixels? data, String? name}) {
    final art = Artwork(
        id: newArtworkId(),
        name: name ?? 'Sketch ${artworks.length + 1}',
        data: data ?? randomFace());
    artworks.add(art);
    _saveArtworks();
    selectArtwork(art.id);
  }

  void cloneArtwork(String id) {
    final source = artworks.where((a) => a.id == id).firstOrNull;
    if (source != null) {
      newArtwork(data: List.of(source.data), name: '${source.name} copy');
    }
  }

  void deleteArtwork(String id) {
    artworks.removeWhere((a) => a.id == id);
    if (artworks.isEmpty) return newArtwork();
    if (currentArtworkId == id) return selectArtwork(artworks.first.id);
    _saveArtworks();
    scheduleSave();
  }

  /// A backup of every face, the name and the skin colour, as text the
  /// player can keep in a note. Same format as the browser studio's.
  String exportBackup() => encodeBackup(Backup(
      username: name,
      skinColor: skinColor,
      preferredColor: clothingColor,
      activeArtworkId: currentArtworkId,
      artworks: artworks));

  /// Adds the faces from a backup (skipping ones already here) and takes its
  /// name and skin. Returns how many faces were new. With [replace] the
  /// backup's faces, ids included, take the place of the ones here.
  int importBackup(String text, {bool replace = false}) {
    final backup = decodeBackup(text);
    if (replace) artworks.clear();
    var added = 0;
    String? active;
    for (final incoming in backup.artworks) {
      final key = encodeAvatar(incoming.data);
      var same = artworks
          .where((a) => a.name == incoming.name && encodeAvatar(a.data) == key)
          .firstOrNull;
      if (same == null) {
        same = Artwork(
            id: replace ? incoming.id : newArtworkId(),
            name: incoming.name,
            data: incoming.data);
        artworks.add(same);
        added++;
      }
      if (incoming.id == backup.activeArtworkId) active = same.id;
    }
    name = backup.username;
    prefs.setString('player_name', name);
    prefs.setBool('chose_name', true);
    if (backup.preferredColor case final color?) {
      clothingColor = color;
      prefs.setString('clothing_color', color);
    }
    skinColor = backup.skinColor;
    prefs.setString('skin_color', skinColor);
    active ??= artworks.any((a) => a.id == currentArtworkId)
        ? currentArtworkId
        : artworks.first.id;
    _saveArtworks();
    selectArtwork(active);
    return added;
  }

  /// Give your character back to the room. The phone keeps your faces and
  /// can sign in again with a room code or a character QR.
  Future<void> leaveCharacter() async {
    final api = _api, player = session?.playerId ?? boundPlayer;
    if (api == null || player == null) return;
    await api.unlink(player);
    _clearClaim();
    _screen = null;
    await refreshSession();
  }

  Profile get profile => Profile(
      id: profileId,
      username: name,
      skinColor: skinColor,
      preferredColor: clothingColor,
      avatar: encodeAvatar(face));

  // ---- Editing ---------------------------------------------------------

  void setName(String value) {
    name = value;
    if (value.trim().isNotEmpty) {
      prefs.setString('player_name', value);
      prefs.setBool('chose_name', true);
    }
    scheduleSave();
  }

  /// The player picked a name, or kept the random one when asked. Until
  /// then a scanned room asks for a name before joining. A signed-in phone
  /// has the account's name.
  bool get choseName => signedIn || (prefs.getBool('chose_name') ?? false);

  /// Kept the random name when asked: do not ask again.
  /// Notifies, so the "Set up your player" checklist ticks the name off
  /// right away instead of on the next unrelated rebuild.
  void keepName() {
    prefs.setBool('chose_name', true);
    notifyListeners();
  }

  /// Saw the "This is you" banner on the room screen after first joining
  /// and closed it. Until then the room screen shows who you are on the TV.
  bool get metPlayer => prefs.getBool('met_player') ?? false;

  void meetPlayer() {
    prefs.setBool('met_player', true);
    notifyListeners();
  }

  void setSkin(String color) {
    skinColor = color;
    prefs.setString('skin_color', color);
    scheduleSave();
  }

  /// Preferred party colour; the host resolves conflicts in join order.
  void setClothing(String color) {
    clothingColor = color;
    prefs.setString('clothing_color', color);
    scheduleSave();
  }

  void setFace(Pixels pixels) {
    if (prefs.getString('starter_artwork') == currentArtworkId) {
      prefs.remove('starter_artwork');
    }
    face = pixels;
    prefs.setString('face', encodeAvatar(pixels));
    currentArtwork.data = List.of(pixels);
    _saveArtworks();
    scheduleSave();
  }

  void scheduleSave() {
    _edits++;
    prefs.setBool('account_dirty', true);
    _saveTimer?.cancel();
    _status(SyncState.saving, 'Saving…');
    _saveTimer = Timer(const Duration(milliseconds: 400), pushProfile);
  }

  void _status(SyncState state, String message) {
    sync = state;
    syncMessage = message;
    notifyListeners();
  }

  /// Sends the profile to the host and onto this phone's character.
  Future<void> pushProfile() async {
    if (_saving) {
      _savePending = true;
      return;
    }
    unawaited(_pushAccount());
    final api = _api;
    if (api == null) {
      _status(
          SyncState.savedLocally,
          signedIn
              ? 'Saved on your phone and your account'
              : 'Saved on your phone');
      return;
    }
    _saving = true;
    try {
      await api.saveProfile(profile);
      final target = claim ?? boundPlayer;
      if (target == null && claimSeat == null) {
        _status(SyncState.savedLocally, 'Saved on your phone');
        return;
      }
      final result = await api.join(profileId,
          claim: target, seat: claimSeat, linkRevision: linkRevision);
      switch (result.status) {
        case 'unlinked':
          _clearClaim();
          _status(SyncState.savedLocally,
              'Controller unlinked. Your character is kept on this phone.');
          return;
        case 'no_such_seat':
          _status(SyncState.warning,
              result.message ?? 'Nobody is on that seat any more.');
          return;
        case 'already_signed_in':
          claim = result.playerId;
          claimSeat = null;
          _bind(result.playerId);
          linkRevision = 0;
          _status(SyncState.warning,
              'Already connected. Your edits update your existing character.');
          _savePending = true;
          return;
      }
      _bind(result.playerId);
      _status(target != null ? SyncState.synced : SyncState.joined,
          target != null ? 'Synced to your character' : 'Joined the party');
      unawaited(refreshSession());
    } on ApiError catch (e) {
      _status(SyncState.warning, e.message);
    } finally {
      _saving = false;
      if (_savePending) {
        _savePending = false;
        unawaited(pushProfile());
      }
    }
  }

  void _bind(String? player) {
    if (player == null) return;
    boundPlayer = player;
    prefs.setString('bound_player', player);
  }

  void _clearClaim() {
    claim = null;
    claimSeat = null;
    linkRevision = 0;
    boundPlayer = null;
    prefs.remove('bound_player');
  }

  /// The scanned destination must survive the email opening a new tab/process.
  String? get pendingRoomDestination {
    final destination = prefs.getString('pending_room_destination');
    final at = prefs.getInt('pending_room_at') ?? 0;
    final age = DateTime.now().millisecondsSinceEpoch - at;
    if (destination == null || age < 0 || age > emailCodeLife.inMilliseconds) {
      return null;
    }
    try {
      return parseHostLink('$hostedOrigin$destination').appDestination;
    } on LinkError {
      return null;
    }
  }

  Future<void> rememberRoomInvitation(HostLink link,
      {bool remember = false}) async {
    final destination = link.appDestination;
    if (destination == null) return;
    await prefs.setString('pending_room_destination', destination);
    await prefs.setInt(
        'pending_room_at', DateTime.now().millisecondsSinceEpoch);
    await prefs.setBool('pending_room_remember', remember);
  }

  String? completedRoomInvitation;
  Future<String>? _joiningInvitation;
  Future<String> resumeRoomInvitation() {
    return _joiningInvitation ??= _resumeRoomInvitation().whenComplete(() {
      _joiningInvitation = null;
    });
  }

  Future<String> _resumeRoomInvitation() async {
    final destination = pendingRoomDestination;
    if (destination == null) return 'Signed in.';
    final link = parseHostLink('$hostedOrigin$destination');
    final remember = prefs.getBool('pending_room_remember') ?? false;
    final message = link.pair != null
        ? await claimHostedSeat(link.pair!, remember: remember)
        : await joinHostedRoom(link.roomCode!, remember: remember);
    completedRoomInvitation = destination;
    if (isGuest) await prefs.setString('guest_room_invitation', destination);
    // Do not erase a different invitation scanned while this request ran.
    if (prefs.getString('pending_room_destination') == destination) {
      await prefs.remove('pending_room_destination');
      await prefs.remove('pending_room_at');
      await prefs.remove('pending_room_remember');
    }
    return message;
  }

  // ---- Connecting -------------------------------------------------------

  /// Opens a scanned or typed lobby link. Returns a message for the user.
  Future<String> connect(HostLink link) async {
    if (link.hosted) {
      if (link.pair != null) return claimHostedSeat(link.pair!);
      if (link.roomCode != null) return joinHostedRoom(link.roomCode!);
      throw const LinkError('Enter the room code shown on the TV.');
    }
    final api = apiFactory(link.base);
    await api.ping();
    final changedHost = _api?.base != link.base;
    _api?.close();
    _api = api;
    await prefs.setString('host', link.base.toString());
    if (changedHost) _clearClaim();
    if (link.claim != null || link.seat != null) {
      claim = link.claim;
      claimSeat = link.seat;
      linkRevision = link.linkRevision;
    }
    startPolling();
    await api.saveProfile(profile);
    if (link.roomCode != null) return joinRoom(link.roomCode!);
    await pushProfile();
    if (link.claim != null || link.seat != null) {
      return 'Connected to your character.';
    }
    return 'Connected. Enter the room code from the lobby to pick up a character.';
  }

  Future<void> disconnect() async {
    _poll?.cancel();
    _api?.close();
    _api = null;
    session = null;
    _screen = null;
    sessionError = null;
    _clearClaim();
    await prefs.remove('host');
    _status(SyncState.savedLocally, 'Saved on your phone');
  }

  Future<String> joinRoom(String code, {bool remember = false}) async {
    final api = _api;
    if (api == null) throw const ApiError('Connect to a Splitscreen Club first.');
    await api.saveProfile(profile);
    await api.joinRoom(code.toUpperCase(), profileId, remember: remember);
    await refreshSession();
    return 'Walk your character to your profile door in the lobby to connect.';
  }

  Future<void> cancelPickup() async {
    await _api?.cancelPickup(profileId);
    await refreshSession();
  }

  /// No controller free: play on this phone as a player of its own.
  Future<void> playOnPhone() async {
    if (inHostedRoom) {
      try {
        await cloud.phoneSeat();
      } finally {
        await refreshHostedRoom();
      }
      return;
    }
    await _api?.phoneSeat(profileId);
    await refreshSession();
  }

  Future<void> setRemember(bool value) async {
    await _api?.remember(profileId, value);
    await refreshSession();
  }

  Future<void> setMainPlayer(bool value) async {
    await _api?.mainPlayer(profileId, value);
    await refreshSession();
  }

  void startPolling() {
    _poll?.cancel();
    unawaited(_refreshAll());
    _poll = Timer.periodic(const Duration(seconds: 4), (_) => _refreshAll());
  }

  Future<void> _refreshAll() async {
    if (_background) return;
    await refreshSession();
    if (inHostedRoom) await refreshHostedRoom();
  }

  Future<void> refreshSession() async {
    final api = _api;
    if (api == null) return;
    try {
      final next = await api.session(profileId);
      final wasLinked = session?.linked ?? false;
      session = next;
      _noteRoom(
          linked: next.linked,
          mainPlayer: next.mainPlayer,
          game: next.currentGame);
      // In a hosted room that room's status decides what shows.
      if (!inHostedRoom) _checkSucceeded();
      if (next.linked && next.playerId != null) {
        _bind(next.playerId);
        claim = next.playerId;
        claimSeat = null;
        linkRevision = next.linkRevision;
        // A lobby pickup links us without a save from this phone; push the
        // latest drawing so the character matches what is on screen.
        if (!wasLinked) unawaited(pushProfile());
      }
      // In a hosted room only that room says what this phone shows. Both
      // answering took the game's page away and loaded it again every check.
      if (!inHostedRoom) {
        final screen = next.linked ? await api.companion(profileId) : null;
        if (!inHostedRoom) _screen = screen;
      }
    } on ApiError catch (e) {
      // A remembered GameNight PC off this Wi-Fi says nothing about a
      // hosted room that works over the internet.
      if (!inHostedRoom) _checkFailed(e);
    }
    if (_disposed) return;
    notifyListeners();
  }

  // ---- GameNight account ----------------------------------------------

  String? accountEmail;
  Account? account;
  int _studioRevision = 0;
  bool _pushingAccount = false, _accountPending = false;

  bool get signedIn => cloud.signedIn;

  /// Shows the Room tab (to join a room) from any page; the home screen
  /// sets it.
  VoidCallback? showRoomTab;

  /// Whether to show the Assistant: only for invited accounts.
  bool get assistantAvailable => signedIn && account?.assistant == true;
  bool get isGuest => cloud.guestToken != null;
  Future<String>? _signInOperation;
  bool get signingIn => _signInOperation != null;

  /// Step 1 of signing in: GameNight emails a code to [email].
  Future<void> requestSignInCode(String email) async {
    await cloud.requestCode(email, returnTo: pendingRoomDestination);
    accountEmail = email.trim().toLowerCase();
    await prefs.setString('account_email', accountEmail!);
    // The emailed link may open the app after it was closed: keep what ties
    // the code to this phone for as long as the code lives.
    await prefs.setString('email_binding', cloud.emailBinding!);
    await prefs.setInt(
        'email_binding_at', DateTime.now().millisecondsSinceEpoch);
  }

  void _restoreEmailBinding() {
    final binding = prefs.getString('email_binding');
    final at = prefs.getInt('email_binding_at') ?? 0;
    final age = DateTime.now().millisecondsSinceEpoch - at;
    if (binding != null && age >= 0 && age < emailCodeLife.inMilliseconds) {
      cloud.emailBinding = binding;
    }
  }

  /// How long an emailed code works.
  static const emailCodeLife = Duration(minutes: 10);

  /// Finishes a sign-in from the link in the email.
  Future<String> signInWithLink(SignInLink link) async {
    if (_signInOperation != null) return _signInOperation!;
    if (signedIn) return 'You are already signed in.';
    if (cloud.emailBinding == null) {
      throw const ApiError(
          'This sign-in link belongs to another phone or browser. '
          'Ask for a new code in this app.');
    }
    return verifySignInCode(link.code);
  }

  /// Step 2: the emailed code signs this phone in. The player saved on the
  /// account comes to the phone (faces saved on this phone are merged in), and the
  /// result is saved back.
  Future<String> verifySignInCode(String code) {
    // Android can deliver an initial link through the live stream too. A
    // pasted code and an arriving email link must also share one exchange.
    return _signInOperation ??= _verifySignInCode(code).whenComplete(() {
      _signInOperation = null;
      notifyListeners();
    });
  }

  Future<String> _verifySignInCode(String code) async {
    await cloud.verifyCode(code);
    await prefs.remove('email_binding');
    await prefs.remove('email_binding_at');
    await prefs.setString('cloud_token', cloud.token!);
    try {
      account = await cloud.me();
      unawaited(push.sync());
      unawaited(PhoneStore.instance?.connect(cloud));
      unawaited(loadPlayLists());
      final doc = await cloud.studio();
      final adopted = _adoptStudio(doc);
      await _pushAccount();
      await _upgradeGuestConnection();
      if (pendingRoomDestination != null) {
        try {
          await resumeRoomInvitation();
        } on ApiError catch (e) {
          sessionError = e.message;
        }
      }
      notifyListeners();
      return adopted
          ? 'Welcome back, $name. Your saved player is here.'
          : 'Signed in. Your player is saved to your account.';
    } on SignedOut {
      await _forgetAccount();
      rethrow;
    }
  }

  /// Changes made since the account last confirmed a save.
  int _edits = 0;

  /// A change on this phone that has not reached the account yet. Until it
  /// has, this phone's faces are not swapped for the account's.
  bool get _accountDirty => prefs.getBool('account_dirty') ?? false;

  /// Takes the account's faces when they changed elsewhere: the account is
  /// where faces live, so one deleted on another device stays deleted here.
  /// Only an edit this phone could not save yet is merged in instead.
  void _syncFromAccount(StudioDocument doc) {
    if (doc.workspace == null) return;
    if (_accountDirty) {
      _adoptStudio(doc);
    } else if (_matchesAccount(doc)) {
      _setStudioRevision(doc.revision);
    } else {
      _adoptStudio(doc, replace: true);
    }
  }

  bool _matchesAccount(StudioDocument doc) {
    final Backup backup;
    try {
      backup = decodeBackup(jsonEncode({
        'username': doc.displayName ?? name,
        'skinColor': doc.skinColor ?? skinColor,
        ...doc.workspace!,
      }));
    } on BackupError {
      return true;
    }
    String key(String? active, List<Artwork> list) => jsonEncode([
          active,
          for (final a in list) [a.id, a.name, encodeAvatar(a.data)]
        ]);
    return key(backup.activeArtworkId, backup.artworks) ==
            key(currentArtworkId, artworks) &&
        (doc.displayName == null || doc.displayName == name) &&
        (doc.skinColor == null || doc.skinColor == skinColor) &&
        (doc.preferredColor == null || doc.preferredColor == clothingColor);
  }

  /// Checks the account for faces saved or deleted on another device.
  Future<void> refreshFaces() async {
    if (!cloud.signedIn || isGuest || _pushingAccount) return;
    try {
      _syncFromAccount(await cloud.studio());
      notifyListeners();
    } on SignedOut {
      await _forgetAccount(clearPlayer: true);
      notifyListeners();
    } on ApiError {
      // Offline: the next resume tries again.
    }
  }

  /// Takes the account's name, skin and faces. False for a new account.
  /// Merges this phone's saved faces in, unless [replace].
  bool _adoptStudio(StudioDocument doc, {bool replace = false}) {
    _setStudioRevision(doc.revision);
    if (doc.preferredColor case final color?) {
      clothingColor = color;
      prefs.setString('clothing_color', color);
    }
    final workspace = doc.workspace;
    // A new account only has a placeholder name; this phone's player wins.
    if (workspace == null) {
      prefs.remove('starter_artwork');
      return false;
    }
    try {
      importBackup(
          jsonEncode({
            'username': doc.displayName ?? name,
            'skinColor': doc.skinColor ?? skinColor,
            'preferredColor': doc.preferredColor ?? clothingColor,
            ...workspace,
          }),
          replace: replace);
      if (replace) prefs.remove('starter_artwork');
      _dropStarterFace();
      if (doc.displayName != null && doc.displayName!.trim().isNotEmpty) {
        name = doc.displayName!;
        prefs.setString('player_name', name);
      }
      if (doc.skinColor != null) {
        skinColor = doc.skinColor!;
        prefs.setString('skin_color', skinColor);
      }
      return true;
    } on Exception {
      return false;
    }
  }

  void _setStudioRevision(int revision) {
    _studioRevision = revision;
    prefs.setInt('studio_revision', revision);
  }

  /// Saves the player and every face to the account.
  Future<void> _pushAccount() async {
    if (!cloud.signedIn && !isGuest) return;
    if (_pushingAccount) {
      _accountPending = true;
      return;
    }
    _pushingAccount = true;
    final edits = _edits;
    try {
      if (isGuest) await cloud.updateGuestProfile(_guestProfile);
      if (!cloud.signedIn) return;
      Future<StudioDocument?> save() => cloud.saveStudio(
          revision: _studioRevision,
          displayName: name.trim().isEmpty ? 'Player' : name.trim(),
          skinColor: skinColor,
          preferredColor: clothingColor,
          avatar: encodeAvatar(face),
          workspace: jsonDecode(exportBackup()) as Map<String, dynamic>);
      var saved = await save();
      if (saved == null) {
        // Another device saved first. This phone is the one being edited
        // right now, so its player wins; the other device reloads it.
        _setStudioRevision((await cloud.studio()).revision);
        saved = await save();
      }
      if (saved != null) {
        _setStudioRevision(saved.revision);
        if (edits == _edits) prefs.remove('account_dirty');
      }
    } on SignedOut {
      await _forgetAccount();
      _status(SyncState.warning,
          'Your sign-in expired. Sign in again to keep your player online.');
    } on ApiError catch (e) {
      _status(SyncState.warning, e.message);
    } finally {
      _pushingAccount = false;
      if (_accountPending) {
        _accountPending = false;
        unawaited(_pushAccount());
      }
    }
  }

  Future<void> signOut() async {
    await push.signOut();
    await PhoneStore.instance?.signOut();
    await cloud.signOut();
    await _forgetAccount(clearPlayer: true);
    notifyListeners();
  }

  /// A signed-out phone shows a new random player, not the account's face:
  /// seeing your own face reads as still being signed in. Signing in again
  /// brings the account's player back.
  void _resetPlayer() {
    name = randomName();
    skinColor = defaultSkin;
    clothingColor = '#55a0ff';
    face = randomFace();
    prefs.setString('player_name', name);
    prefs.setBool('chose_name', false);
    prefs.setString('skin_color', skinColor);
    prefs.setString('clothing_color', clothingColor);
    prefs.setString('face', encodeAvatar(face));
    artworks.clear();
    prefs.remove('artworks');
    prefs.remove('current_artwork');
    _loadArtworks(firstRun: true);
    scheduleSave();
  }

  /// Deletes the account online, then forgets it here. The player stays.
  Future<void> deleteAccount() async {
    await cloud.deleteAccount();
    await _forgetAccount();
    accountEmail = null;
    await prefs.remove('account_email');
    notifyListeners();
  }

  Future<void> setRecommendations(bool on) async {
    await cloud.setRecommendations(account?.preferences ?? const {}, on);
    account = await cloud.me();
    notifyListeners();
  }

  Future<String> requestEmailChange(String email) =>
      cloud.requestEmailChange(email);

  Future<void> confirmEmailChange(String request, String code) async {
    accountEmail = await cloud.verifyEmailChange(request, code);
    await prefs.setString('account_email', accountEmail!);
    account = await cloud.me();
    notifyListeners();
  }

  Future<void> _forgetAccount({bool clearPlayer = false}) async {
    if (clearPlayer) _resetPlayer();
    cloud.token = null;
    account = null;
    wantToPlay = null;
    lastPlayed = const {};
    if (!isGuest) {
      hostedRoom = null;
      _screen = null;
      companionError = null;
      inHostedRoom = false;
      await prefs.remove('hosted_room');
    }
    await prefs.remove('cloud_token');
    await prefs.remove('studio_revision');
    _studioRevision = 0;
  }

  /// Loads the account on startup, so the name shows and the token is known
  /// to still work.
  Future<void> loadAccount() async {
    try {
      if (cloud.browserCookies) {
        if (!await cloud.restoreBrowserSession()) {
          if (account != null || inHostedRoom) {
            await _forgetAccount(clearPlayer: account != null);
          }
          if (isGuest) await refreshHostedRoom();
          notifyListeners();
          return;
        }
        await prefs.setString('cloud_token', cloud.token!);
      }
      if (!cloud.signedIn) {
        if (isGuest) await refreshHostedRoom();
        return;
      }
      account = await cloud.me();
      unawaited(push.sync());
      unawaited(PhoneStore.instance?.connect(cloud));
      unawaited(loadPlayLists());
      if (!isGuest && !_pushingAccount) {
        _syncFromAccount(await cloud.studio());
      }
      await _upgradeGuestConnection();
      if (pendingRoomDestination != null) {
        _syncFromAccount(await cloud.studio());
        try {
          await resumeRoomInvitation();
        } on ApiError catch (e) {
          sessionError = e.message;
        }
      }
      if (inHostedRoom) startPolling();
      _roomWatch ??= Timer.periodic(
          const Duration(seconds: 10), (_) => unawaited(findHostedRoom()));
      await findHostedRoom();
    } on SignedOut {
      await _forgetAccount(clearPlayer: true);
    } on ApiError {
      // Offline: keep the token and try again later.
    }
    notifyListeners();
  }

  Timer? _roomWatch;

  /// Linked (or waiting at a door) through the local network session.
  bool get _linkedLocally =>
      _api != null &&
      ((session?.linked ?? false) || (session?.waiting ?? false));

  /// Signed in without a room on this phone: a player picked up at its door
  /// on the TV, or waiting there, brings this phone into that room without
  /// scanning anything.
  Future<void> findHostedRoom() async {
    // A scanned invitation still being resumed decides the room itself. A
    // phone that knows the GameNight PC on the local network but is not
    // linked there still looks: the lobby may have picked this account up
    // through the cloud room.
    if (!cloud.signedIn ||
        isGuest ||
        inHostedRoom ||
        _linkedLocally ||
        pendingRoomDestination != null) {
      return;
    }
    try {
      final token = cloud.roomIdentity;
      final room = await cloud.roomStatus();
      if (room.none ||
          inHostedRoom ||
          _linkedLocally ||
          token != cloud.roomIdentity ||
          _disposed) {
        return;
      }
      await _enterHostedRoom();
    } on SignedOut {
      await _forgetAccount(clearPlayer: true);
      notifyListeners();
    } on ApiError {
      // Offline: the next check tries again.
    }
  }

  // ---- Hosted rooms (joined by room code over the internet) ------------

  bool inHostedRoom = false;
  HostedRoom? hostedRoom;

  /// Guest room credentials are deliberately separate from account sign-in.
  Map<String, dynamic> get _guestProfile => {
        'display_name': name,
        'skin_color': skinColor,
        'preferred_color': clothingColor,
        'avatar': encodeAvatar(face),
      };

  Future<String> _joinAsGuest({String? code, String? ticket}) async {
    if (isGuest &&
        hostedRoom?.code == code &&
        code != null &&
        !hostedRoom!.none) {
      return _guestJoinMessage;
    }
    hostedRoom = await cloud.joinGuest(
        code: code, ticket: ticket, profile: _guestProfile);
    await prefs.setString('guest_room_token', cloud.guestToken!);
    await _enterHostedRoom();
    return _guestJoinMessage;
  }

  String get _guestJoinMessage => hostedRoom?.choosingPlayer == true
      ? 'Choose your player.'
      : hostedRoom?.connected == true
          ? 'Connected to the room.'
          : 'Connect a controller to join the game.';

  Future<void> chooseGuestSeat(Map<String, dynamic> seat) async {
    try {
      await cloud.chooseGuestSeat(seat);
    } finally {
      await refreshHostedRoom();
    }
  }

  Future<void> _upgradeGuestConnection() async {
    if (!isGuest || !signedIn) return;
    try {
      await cloud.upgradeGuest();
      await prefs.remove('guest_room_token');
      await prefs.remove('guest_room_invitation');
      await refreshHostedRoom();
    } on ApiError catch (e) {
      sessionError = e.message;
    }
  }

  Future<void> _forgetGuestRoom() async {
    cloud.guestToken = null;
    await prefs.remove('guest_room_token');
    await prefs.remove('guest_room_invitation');
    await prefs.remove('hosted_room');
    inHostedRoom = false;
    hostedRoom = null;
    _screen = null;
    completedRoomInvitation = null;
  }

  Future<String> joinHostedRoom(String code, {bool remember = false}) async {
    if (!cloud.signedIn || isGuest) {
      return _joinAsGuest(code: code.toUpperCase());
    }
    await _pushAccount();
    await cloud.joinRoom(code.toUpperCase(), remember: remember);
    await _enterHostedRoom();
    return hostedRoom?.connected ?? false
        ? 'Connected to the room.'
        : 'Walk your character to your door in the lobby to connect.';
  }

  /// A hosted lobby's QR: connect straight to that seat.
  Future<String> claimHostedSeat(String ticket, {bool remember = false}) async {
    if (!cloud.signedIn || isGuest) return _joinAsGuest(ticket: ticket);
    await _pushAccount();
    await cloud.claim(ticket, remember: remember);
    await _enterHostedRoom();
    return 'Connected to the room.';
  }

  Future<void> _enterHostedRoom() async {
    inHostedRoom = true;
    await prefs.setBool('hosted_room', true);
    startPolling();
    await refreshHostedRoom();
  }

  /// Table bug reports this phone described or waved off.
  final Set<String> _answeredBugs = {};

  /// A bug reported at this table that this phone has not answered.
  TableBug? get pendingBug {
    final bug = hostedRoom?.bug;
    return bug == null || _answeredBugs.contains(bug.id) ? null : bug;
  }

  /// Open betas this phone answered or waved off (game@version).
  final Set<String> _answeredBetas = {};

  /// An open beta this table just played that this phone has not answered.
  TableBeta? get pendingBeta {
    final beta = hostedRoom?.beta;
    return beta == null || _answeredBetas.contains(beta.key) ? null : beta;
  }

  /// Tell the beta's maker how it was (rating 0 and no text: not now).
  Future<void> answerBeta(TableBeta beta, int rating, String text) async {
    _answeredBetas.add(beta.key);
    notifyListeners();
    try {
      await cloud.answerBeta(beta, rating, text);
    } catch (e) {
      _answeredBetas.remove(beta.key);
      notifyListeners();
      rethrow;
    }
  }

  /// Describe the table's bug (or wave it off with empty `text`).
  Future<void> answerBug(String id, String text) async {
    await cloud.describeBug(id, text);
    _answeredBugs.add(id);
    notifyListeners();
  }

  Future<void> refreshHostedRoom() async {
    if (!cloud.hasRoomSession) return;
    try {
      final token = cloud.roomIdentity;
      final room = await cloud.roomStatus();
      if (!inHostedRoom || token != cloud.roomIdentity || _disposed) return;
      if (room.none && !isGuest) {
        // The room ended or let us go: drop it instead of showing a dead one.
        _forgetHostedRoom();
        await prefs.remove('hosted_room');
        notifyListeners();
        return;
      }
      hostedRoom = room;
      _noteRoom(
          linked: room.connected,
          mainPlayer: room.mainPlayer,
          game: room.current);
      _checkSucceeded();
      companionError = null;
      if (!room.connected) {
        _screen = null;
      } else {
        try {
          final response =
              await cloud.request('GET', '/v1/rooms/companion?lobby=1');
          if (!inHostedRoom || token != cloud.roomIdentity || _disposed) return;
          final next = response is Map<String, dynamic>
              ? Companion.fromJson(response)
              : null;
          if (next?.url case final String path) {
            final url = cloud.base.resolve(path);
            if (url.origin != cloud.base.origin ||
                !url.path.startsWith('/v1/companion/')) {
              throw const ApiError('Invalid phone screen address.', 422);
            }
          }
          _showHostedScreen(next);
        } on GuestRoomExpired catch (e) {
          await _forgetGuestRoom();
          sessionError = e.message;
        } on SignedOut {
          rethrow;
        } on ApiError catch (e) {
          // One dropped request keeps the phone screen that already works.
          if (!_transient(e) || _screen == null) {
            _screen = null;
            // In the lobby the pad is an extra; a game needs its screen.
            if (room.current != null) {
              companionError = 'Phone controls could not connect. Retrying…';
            }
          }
        }
      }
    } on GuestRoomExpired catch (e) {
      await _forgetGuestRoom();
      sessionError = e.message;
    } on SignedOut {
      await _forgetAccount(clearPlayer: true);
    } on ApiError catch (e) {
      _checkFailed(e);
    }
    notifyListeners();
  }

  /// Always leaves on this phone, also when the room is already gone and
  /// the server answers 401 or 404: there is nothing left to leave there.
  Future<void> leaveHostedRoom() async {
    final room = hostedRoom;
    final guest = isGuest;
    try {
      if (guest) {
        await cloud.leaveGuest();
      } else if (room != null && room.waiting) {
        await cloud.cancelPickup();
      } else {
        await cloud.leaveRoom();
      }
    } on GuestRoomExpired {
      // Already revoked.
    } on SignedOut {
      await _forgetAccount(clearPlayer: true);
    } on ApiError {
      // Unreachable or gone; the room is forgotten here either way.
    }
    if (guest) await _forgetGuestRoom();
    _forgetHostedRoom();
    await prefs.remove('hosted_room');
    if (_api == null) _poll?.cancel();
    notifyListeners();
  }

  void _forgetHostedRoom() {
    hostedRoom = null;
    _screen = null;
    companionError = null;
    sessionError = null;
    inHostedRoom = false;
  }

  Future<void> setHostedRemember(bool value) async {
    final code = hostedRoom?.code;
    if (code == null) return;
    await cloud.remember(code, value);
    await refreshHostedRoom();
  }

  Future<void> setHostedMainPlayer(bool value) async {
    final code = hostedRoom?.code;
    if (code == null) return;
    await cloud.mainPlayer(code, value);
    await refreshHostedRoom();
  }

  // ---- Want to play and play history ---------------------------------

  /// Games this account wants to play next, oldest wish first. Null until
  /// loaded, or when signed out.
  List<String>? wantToPlay;

  /// When this account last played each game, in epoch seconds.
  Map<String, int> lastPlayed = const {};
  Object? _wantQueuedFor;

  Future<void> loadPlayLists() async {
    final account = cloud.token;
    if (account == null) {
      wantToPlay = null;
      lastPlayed = const {};
      return;
    }
    try {
      final results =
          await Future.wait<Object>([cloud.wantToPlay(), cloud.lastPlayed()]);
      if (cloud.token != account) return;
      wantToPlay = results[0] as List<String>;
      lastPlayed = results[1] as Map<String, int>;
      notifyListeners();
    } catch (_) {
      // Offline or signed out: the lists stay as they were.
    }
  }

  /// Saves or forgets that the player wants to play [game] next time.
  Future<void> setWantToPlay(String game, bool want) async {
    final before = wantToPlay ?? const <String>[];
    wantToPlay = want
        ? [...before.where((g) => g != game), game]
        : [...before.where((g) => g != game)];
    notifyListeners();
    try {
      await cloud.setWantToPlay(game, want);
    } catch (_) {
      wantToPlay = before;
      notifyListeners();
      rethrow;
    }
  }

  /// On joining a room, the games the player wants to play go to the front
  /// of its queue, oldest wish first. Once per room.
  void _queueWantedOnJoin() {
    final wanted = wantToPlay;
    if (wanted == null) return;
    final controls = roomControlsFor(this);
    if (controls == null || controls.target == _wantQueuedFor) return;
    _wantQueuedFor = controls.target;
    if (wanted.isNotEmpty) unawaited(_queueWanted(controls, wanted));
  }

  Future<void> _queueWanted(RoomControls controls, List<String> wanted) async {
    try {
      final host = {for (final g in await controls.games()) g.id};
      final games = [
        for (final g in wanted)
          if (host.isEmpty || host.contains(g)) g
      ];
      // An online room only takes one pick as its next game.
      final picks = controls is CloudRoomControls ? games.take(1) : games;
      for (final game in picks) {
        await controls.addToQueue(game);
      }
    } catch (_) {
      // The room can still be played; the list stays for next time.
    }
  }

  bool _disposed = false;

  @override
  void notifyListeners() {
    if (_leftFullscreen != currentPlay?.key) _leftFullscreen = null;
    if (!_disposed) {
      _queueWantedOnJoin();
      super.notifyListeners();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    push.dispose();
    _poll?.cancel();
    _roomWatch?.cancel();
    _saveTimer?.cancel();
    _api?.close();
    cloud.close();
    super.dispose();
  }
}
