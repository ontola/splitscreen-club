import 'package:flutter/material.dart';

import '../account.dart' show TableBeta, TableBug;
import '../app_state.dart';
import '../report_scope.dart';
import '../link.dart';
import 'package:flutter/services.dart' show Clipboard, ClipboardData;
import 'package:share_plus/share_plus.dart';
import 'package:url_launcher/url_launcher.dart';

import '../navigation/browser_host_stub.dart'
    if (dart.library.js_interop) '../navigation/browser_host_web.dart';
import '../navigation/host_room.dart';
import '../theme.dart';
import '../layout.dart';
import '../widgets/name_dialog.dart';
import '../widgets/onboarding.dart';
import '../widgets/room_code_field.dart';
import 'scanner_screen.dart';
import 'feedback_screen.dart';
import 'game_screen.dart';
import 'playlist_screen.dart';
import 'room_log_screen.dart';

/// Connect to a GameNight on this network and see where you stand in it.
class RoomScreen extends StatefulWidget {
  final AppState state;
  final int initialSection;

  /// The OS share sheet; tests pass a fake.
  final Future<ShareResult> Function(ShareParams)? share;
  const RoomScreen({
    super.key,
    required this.state,
    this.initialSection = 0,
    this.share,
  });

  @override
  State<RoomScreen> createState() => RoomScreenState();
}

class RoomScreenState extends State<RoomScreen> {
  final _address = TextEditingController();
  final _code = TextEditingController();
  final _betaWords = TextEditingController();

  /// The beta card's thumbs: 1 up, -1 down, 0 none yet.
  int _betaRating = 0;

  /// The game shows first on the one room screen, so nothing to switch.
  void showCurrentGame() {}

  @override
  void initState() {
    super.initState();
    // A link to the playlist opens the whole playlist over the room.
    if (widget.initialSection == 1) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        PlaylistScreen.open(context, state);
      });
    }
  }

  bool _busy = false;
  bool _rememberJoin = false;
  String? _error;

  AppState get state => widget.state;

  @override
  void dispose() {
    _address.dispose();
    _code.dispose();
    _betaWords.dispose();
    super.dispose();
  }

  Future<void> _run(Future<String?> Function() action) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      final message = await action();
      if (mounted && message != null) toast(context, message);
    } catch (e) {
      if (mounted) setState(() => _error = e.toString());
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// The link being opened now. On the web the launch link arrives twice
  /// (the page address and the link stream); one name question and one join.
  String? _opening;

  Future<void> openLink(String text) async {
    if (_opening == text) return;
    _opening = text;
    try {
      await _openLink(text);
    } finally {
      if (_opening == text) _opening = null;
    }
  }

  Future<void> _openLink(String text) async {
    try {
      final link = parseHostLink(text);
      if (link.appDestination != null) {
        if (state.inHostedRoom &&
            state.completedRoomInvitation == link.appDestination) {
          return;
        }
        await state.rememberRoomInvitation(link);
        await _askNameOnce();
        await _joinAction(state.resumeRoomInvitation);
      } else {
        await _askNameOnce();
        await _joinAction(() => state.connect(link));
      }
    } catch (e) {
      if (mounted) setState(() => _error = e.toString());
    }
  }

  /// A new, signed-out player names themselves before the room shows them.
  Future<void> _askNameOnce() async {
    if (state.choseName || !mounted) return;
    await askName(context, state);
  }

  Future<void> _joinAction(Future<String> Function() action) => _run(action);

  Future<void> scan() async {
    final text = await Navigator.of(context)
        .push<String>(MaterialPageRoute(builder: (_) => const ScannerScreen()));
    if (text != null) await openLink(text);
  }

  Future<void> _joinCode() async {
    final code = _code.text.trim().toUpperCase();
    if (!isRoomCode(code)) {
      // Codes never use I, L, O, 0 or 1, so this cannot be a room.
      setState(
        () => _error = 'No room with that code. Check the code on the TV.',
      );
      _code.clear();
      return;
    }
    // A computer that can host plays along as another couch: the room's
    // game on this screen, with this computer's controllers. Its page has
    // "Use this as a controller" for the other way (Joep, 25 November 2026).
    if (state.host == null && canHostInThisBrowser()) {
      _code.clear();
      await playOnThisScreen(code);
      return;
    }
    await _askNameOnce();
    // On a GameNight's Wi-Fi the code picks up a character there; otherwise
    // it is an online room, like the website's join page.
    if (state.host != null && state.sessionError == null) {
      await _run(() => state.joinRoom(code, remember: _rememberJoin));
    } else {
      await state.rememberRoomInvitation(
        HostLink(Uri.parse(hostedOrigin), roomCode: code),
        remember: _rememberJoin,
      );
      await _joinAction(state.resumeRoomInvitation);
    }
    _code.clear();
  }

  @override
  Widget build(BuildContext context) {
    final connected = state.host != null;
    return ListenableBuilder(
      listenable: state,
      builder: (context, _) {
        final cards = [
          if (_error != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _error!,
                style: const TextStyle(color: GnColors.warn),
              ),
            ),
          if (state.inHostedRoom)
            ..._hostedCards()
          // A Splitscreen Club PC this phone knew, but no character there
          // yet: the same clean join page, with that PC as a footnote.
          else if (!connected ||
              !((state.session?.linked ?? false) ||
                  (state.session?.waiting ?? false)))
            ..._connectCards()
          else
            ..._roomCards(),
        ];
        final linked = state.inHostedRoom
            ? state.hostedRoom?.connected ?? false
            : state.session?.linked ?? false;
        if (!linked) {
          return ContentWidth(
            child: ListView(
              padding: const EdgeInsets.fromLTRB(16, 12, 16, 24),
              children: cards,
            ),
          );
        }
        // One screen: the game, then the playlist cut short, then the room.
        final leave = Padding(
          padding: const EdgeInsets.only(top: 16),
          child: OutlinedButton.icon(
            onPressed: _busy ? null : _leave,
            icon: const Icon(Icons.logout, size: 18),
            label: const Text('Leave room'),
          ),
        );
        final bug = state.pendingBug;
        final beta = state.pendingBeta;
        final meet = state.metPlayer
            ? null
            : MeetYourPlayer(
                key: const ValueKey('meet-player-banner'),
                state: state,
              );
        final game = GameScreen(
          state: state,
          onJoin: () {},
          above: bug == null && beta == null
              ? meet
              : Column(children: [
                  if (bug != null) _bugCard(bug),
                  if (beta != null) _betaCard(beta),
                  if (meet != null) meet,
                ]),
          below: [...cards, if (!state.inHostedRoom) leave],
        );
        // A game's phone screen fills the page, so the way out stays on top.
        if (state.companion?.url == null) return game;
        return Column(
          children: [
            // Hidden, never removed: the game page below must keep its state.
            Visibility(visible: !state.companionFullscreen, child: _roomBar()),
            Expanded(child: game),
          ],
        );
      },
    );
  }

  /// Someone at the table pressed Back+Y (or F4): ask this phone what went
  /// wrong, with the host's screenshot.
  Widget _bugCard(TableBug bug) {
    final title = bug.title ?? 'the room';
    return Container(
      key: const ValueKey('table-bug'),
      margin: const EdgeInsets.fromLTRB(16, 8, 16, 4),
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
      decoration: BoxDecoration(
        color: GnColors.card,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: GnColors.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              const Icon(Icons.bug_report_outlined, color: GnColors.accent),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  'Bug reported in $title',
                  style: const TextStyle(
                    fontSize: 16,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 6),
          const Text(
            'What went wrong? Say it in a few words; the screenshot is already sent.',
            style: TextStyle(color: GnColors.muted, height: 1.4),
          ),
          const SizedBox(height: 10),
          Row(
            children: [
              FilledButton.icon(
                key: const ValueKey('table-bug-describe'),
                onPressed: () => _describeBug(bug),
                icon: const Icon(Icons.mic_rounded, size: 18),
                label: const Text('Describe it'),
              ),
              const SizedBox(width: 8),
              TextButton(
                key: const ValueKey('table-bug-dismiss'),
                onPressed: () => state.answerBug(bug.id, '').catchError((_) {}),
                child: const Text('Not now'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  /// The table just played an open beta: its maker asks everyone seated,
  /// guests too, how it was (thumbs and a few words).
  Widget _betaCard(TableBeta beta) {
    Widget thumb(int value, IconData icon, String label) => Expanded(
          child: OutlinedButton.icon(
            key: ValueKey('table-beta-${value > 0 ? 'up' : 'down'}'),
            style: OutlinedButton.styleFrom(
              backgroundColor: _betaRating == value
                  ? GnColors.accent.withValues(alpha: 0.18)
                  : null,
              side: BorderSide(
                  color:
                      _betaRating == value ? GnColors.accent : GnColors.border),
            ),
            onPressed: () => setState(() => _betaRating = value),
            icon: Icon(icon, size: 18),
            label: Text(label),
          ),
        );
    Future<void> answer(int rating, String text) async {
      try {
        await state.answerBeta(beta, rating, text);
        _betaWords.clear();
        if (mounted) setState(() => _betaRating = 0);
      } catch (e) {
        if (mounted) setState(() => _error = '$e');
      }
    }

    return Container(
      key: const ValueKey('table-beta'),
      margin: const EdgeInsets.fromLTRB(16, 8, 16, 4),
      padding: const EdgeInsets.fromLTRB(16, 14, 16, 10),
      decoration: BoxDecoration(
        color: GnColors.card,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(color: GnColors.accent.withValues(alpha: 0.6)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          const Text(
            'BETA',
            style: TextStyle(
                color: GnColors.accent,
                fontSize: 12,
                fontWeight: FontWeight.w800,
                letterSpacing: 1.2),
          ),
          const SizedBox(height: 2),
          Text(
            'How was ${beta.title}?',
            style: const TextStyle(fontSize: 16, fontWeight: FontWeight.w700),
          ),
          const SizedBox(height: 6),
          const Text(
            'It is still being made. Tell its maker what worked and what did not.',
            style: TextStyle(color: GnColors.muted, height: 1.4),
          ),
          const SizedBox(height: 10),
          Row(children: [
            thumb(1, Icons.thumb_up_alt_outlined, 'Fun'),
            const SizedBox(width: 8),
            thumb(-1, Icons.thumb_down_alt_outlined, 'Not yet'),
          ]),
          const SizedBox(height: 8),
          TextField(
            key: const ValueKey('table-beta-words'),
            controller: _betaWords,
            minLines: 1,
            maxLines: 4,
            maxLength: 2000,
            decoration: const InputDecoration(
              hintText: 'What should change? (optional)',
              counterText: '',
            ),
          ),
          const SizedBox(height: 8),
          Row(
            children: [
              ListenableBuilder(
                listenable: _betaWords,
                builder: (context, _) => FilledButton(
                  key: const ValueKey('table-beta-send'),
                  onPressed: _betaRating == 0 && _betaWords.text.trim().isEmpty
                      ? null
                      : () => answer(_betaRating, _betaWords.text.trim()),
                  child: const Text('Send'),
                ),
              ),
              const SizedBox(width: 8),
              TextButton(
                key: const ValueKey('table-beta-dismiss'),
                onPressed: () => answer(0, ''),
                child: const Text('Not now'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  void _describeBug(TableBug bug) {
    final reports = ReportScope.of(context);
    if (reports == null) return;
    Navigator.of(context).push(
      MaterialPageRoute<void>(
        settings: const RouteSettings(name: 'feedback'),
        builder: (_) => FeedbackScreen(
          reports: reports,
          bug: bug,
          bugScreenshot: state.cloud.bugScreenshot().catchError((_) => null),
          onBug: (text) => state.answerBug(bug.id, text),
        ),
      ),
    );
  }

  /// Always on top while in a room, whichever section shows: where you are
  /// and the way out.
  Widget _roomBar() {
    final hosted = state.inHostedRoom;
    final code = hosted ? state.hostedRoom?.code : null;
    final error = state.sessionError;
    final title = code != null
        ? 'Room $code'
        : hosted
            ? 'Your room'
            : 'Splitscreen Club at ${state.host?.authority ?? ''}';
    final name = hosted ? state.name : state.session?.playerName ?? state.name;
    return ContentWidth(
      child: Container(
        key: const ValueKey('room-bar'),
        margin: const EdgeInsets.fromLTRB(16, 8, 16, 4),
        padding: const EdgeInsets.fromLTRB(14, 8, 8, 8),
        decoration: BoxDecoration(
          color: GnColors.card,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: GnColors.border),
        ),
        child: Row(
          children: [
            Icon(
              error != null ? Icons.wifi_off : Icons.circle,
              size: error != null ? 20 : 10,
              color: error != null ? GnColors.warn : GnColors.ok,
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: const TextStyle(fontWeight: FontWeight.w700),
                  ),
                  Text(
                    error ?? 'Playing as $name',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 13,
                      color: error != null ? GnColors.warn : GnColors.muted,
                    ),
                  ),
                ],
              ),
            ),
            const SizedBox(width: 8),
            OutlinedButton.icon(
              onPressed: _busy ? null : _leave,
              icon: const Icon(Icons.logout, size: 18),
              label: const Text('Leave room'),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _leave() async {
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Leave this room?'),
        content: const Text(
          'Your player and faces stay on this phone. Scan the QR or enter the room code to come back.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Stay'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Leave room'),
          ),
        ],
      ),
    );
    if (sure != true) return;
    await _run(() async {
      if (state.inHostedRoom) {
        await state.leaveHostedRoom();
      } else {
        await state.disconnect();
      }
      return 'You left the room. Your player is kept.';
    });
  }

  Widget _codeField() => Semantics(
        label: 'Room code, six characters',
        child: RoomCodeField(
          controller: _code,
          enabled: !_busy,
          onChanged: (value) {
            if (value.length == 6) _joinCode();
          },
        ),
      );

  Widget _rememberBox() => CheckboxListTile(
        contentPadding: EdgeInsets.zero,
        value: _rememberJoin,
        onChanged: (v) => setState(() => _rememberJoin = v ?? false),
        title: const Text('Remember me on this Splitscreen Club'),
        controlAffinity: ListTileControlAffinity.leading,
      );

  List<Widget> _hostedCards() {
    final room = state.hostedRoom;
    final connected = room?.connected ?? false;
    final waiting = room?.waiting ?? false;
    final choosing = room?.canChoosePlayer ?? false;
    return [
      if (!connected && !choosing && (waiting || room?.choosingPlayer == true))
        ...joinSteps(state),
      if (choosing)
        Section(
          title: 'Choose your player',
          children: [
            Hint(
              waiting
                  ? 'Pick the player you are holding the controller for, or walk it to your door on the TV.'
                  : 'Pick the player you are using on the TV.',
            ),
            const SizedBox(height: 12),
            for (final seat in room!.seats)
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: FilledButton.tonal(
                  onPressed: _busy || seat['available'] != true
                      ? null
                      : () => _run(() async {
                            await state.chooseGuestSeat(seat);
                            return 'Connected to the room.';
                          }),
                  child: Text(
                    seat['name'] as String? ??
                        'Player ${(seat['index'] as num? ?? 0).toInt() + 1}',
                  ),
                ),
              ),
          ],
        ),
      if (room != null && (waiting || room.choosingPlayer))
        _phoneSeatCard(asked: room.phoneSeat),
      Section(
        title: room?.code == null ? 'Your room' : 'Room ${room!.code}',
        children: [
          Row(
            children: [
              Icon(
                state.sessionError != null
                    ? Icons.wifi_off
                    : connected
                        ? Icons.check_circle
                        : Icons.hourglass_top,
                color: state.sessionError != null
                    ? GnColors.warn
                    : connected
                        ? GnColors.ok
                        : GnColors.muted,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  state.sessionError ??
                      (room == null
                          ? 'Checking your room…'
                          : connected
                              ? 'Connected as ${state.name} · '
                                  '${room.players} ${room.players == 1 ? 'player' : 'players'}'
                              : choosing
                                  ? 'Choose your player above'
                                  : waiting
                                      ? 'Waiting for a controller'
                                      : 'Not in a room any more'),
                  style: const TextStyle(
                    fontSize: 16,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
          // The big press A step above says the rest while nobody is up.
          if (!connected &&
              (choosing || !(waiting || room?.choosingPlayer == true))) ...[
            const SizedBox(height: 8),
            Hint(
              room?.choosingPlayer == true
                  ? 'No account needed.'
                  : choosing
                      ? 'Not listed? Press A on your controller first.'
                      : waiting
                          ? 'Press A on a controller. Your player shows up here to choose.'
                          : 'The pickup expired or you left. Enter the room code again.',
            ),
          ],
          if (connected && !room!.fresh)
            const Padding(
              padding: EdgeInsets.only(top: 8),
              child: Hint(
                'The Splitscreen Club PC has not checked in for a moment.',
              ),
            ),
          if (!state.isGuest && room != null && (connected || waiting)) ...[
            const SizedBox(height: 4),
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              value: room.mainPlayer,
              onChanged: _busy
                  ? null
                  : (v) => _run(() async {
                        await state.setHostedMainPlayer(v);
                        return v
                            ? 'You are the main player on this Splitscreen Club.'
                            : 'Your player will no longer appear automatically.';
                      }),
              title: const Text('Main player on this Splitscreen Club'),
              subtitle: const Text(
                'Wait at the door when Splitscreen Club starts.',
              ),
            ),
            if (!room.mainPlayer)
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: room.remembered,
                onChanged: _busy
                    ? null
                    : (v) => _run(() async {
                          await state.setHostedRemember(v);
                          return v
                              ? 'Your player will be waiting here next time.'
                              : 'Your player will no longer be remembered here.';
                        }),
                title: const Text('Remember me on this Splitscreen Club'),
              ),
          ],
          // A computer here as a controller can play along on its own screen.
          if (room?.code != null && canHostInThisBrowser()) ...[
            const SizedBox(height: 12),
            Align(
              alignment: Alignment.centerLeft,
              child: FilledButton.icon(
                key: const ValueKey('room-play-here'),
                onPressed: () => playOnThisScreen(room!.code!),
                icon: const Icon(Icons.tv, size: 18),
                label: const Text('Play on this screen'),
              ),
            ),
          ],
          // Invite and the way out sit with the room they belong to.
          const SizedBox(height: 12),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              if (room?.code != null && (connected || waiting))
                Builder(
                  builder: (anchor) => OutlinedButton.icon(
                    key: const ValueKey('room-invite'),
                    onPressed: () => _invite(anchor, room!.code!),
                    icon: const Icon(Icons.share, size: 18),
                    label: const Text('Invite'),
                  ),
                ),
              OutlinedButton.icon(
                key: const ValueKey('room-leave'),
                onPressed: _busy
                    ? null
                    : connected
                        ? _leave
                        : () => _run(() async {
                              await state.leaveHostedRoom();
                              return waiting
                                  ? 'Pickup cancelled.'
                                  : 'You left the room. Your player is kept.';
                            }),
                icon: const Icon(Icons.logout, size: 18),
                label: Text(waiting ? 'Cancel pickup' : 'Leave room'),
              ),
            ],
          ),
        ],
      ),
      if (connected) RoomLogPeek(state: state),
      if (room != null && room.none)
        Section(title: 'Room code', children: [_codeField(), _rememberBox()]),
    ];
  }

  /// The OS share sheet with the room's full join link. Falls back to
  /// copying where there is no share target.
  Future<void> _invite(BuildContext anchor, String code) async {
    final link = roomInviteLink(code);
    final box = anchor.findRenderObject() as RenderBox?;
    try {
      final result = await (widget.share ?? SharePlus.instance.share)(
        ShareParams(
          text: 'Join my Splitscreen Club room $code: $link',
          subject: 'Join my Splitscreen Club room',
          title: 'Invite to room $code',
          sharePositionOrigin:
              box == null ? null : box.localToGlobal(Offset.zero) & box.size,
        ),
      );
      if (result.status != ShareResultStatus.unavailable) return;
    } catch (_) {
      // No share sheet here: copy instead.
    }
    try {
      await Clipboard.setData(ClipboardData(text: link.toString()));
      if (mounted) toast(context, 'Link copied');
    } catch (_) {
      if (mounted) toast(context, link.toString());
    }
  }

  /// More phones than controllers: a phone can play as a player of its own,
  /// in games played on phones. Late is fine, also while a game runs.
  Widget _phoneSeatCard({required bool asked}) => Section(
        title: 'No controller?',
        children: [
          Hint(
            asked
                ? 'Adding your player to the party…'
                : 'Play on this phone instead. You join games that are played on '
                    'phones, also when one has already started.',
          ),
          const SizedBox(height: 12),
          OutlinedButton.icon(
            style: OutlinedButton.styleFrom(foregroundColor: GnColors.muted),
            onPressed: _busy || asked
                ? null
                : () => _run(() async {
                      await state.playOnPhone();
                      return 'Taking a seat on this phone.';
                    }),
            icon: const Icon(Icons.smartphone, size: 18),
            label: const Text('Play on this phone'),
          ),
        ],
      );

  List<Widget> _connectCards() => [
        if (state.sessionError != null &&
            (state.host == null || state.pendingRoomDestination != null))
          Section(
            title: state.pendingRoomDestination != null
                ? 'Could not join this room'
                : 'Could not reach Splitscreen Club',
            children: [
              Text(
                state.sessionError!,
                style: const TextStyle(color: GnColors.warn),
              ),
              if (state.pendingRoomDestination != null) ...[
                const SizedBox(height: 12),
                FilledButton(
                  onPressed: _busy
                      ? null
                      : () => _joinAction(state.resumeRoomInvitation),
                  child: const Text('Try again'),
                ),
              ],
            ],
          ),
        // Bare, narrow block: the code field is 360 wide, so the rest is too.
        Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 360),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                const SizedBox(height: 24),
                const Text(
                  'Join a room',
                  style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700),
                ),
                const SizedBox(height: 4),
                const Hint('The QR and the room code are on the TV.'),
                const SizedBox(height: 16),
                FilledButton.icon(
                  style: FilledButton.styleFrom(
                    minimumSize: const Size.fromHeight(56),
                  ),
                  onPressed: _busy ? null : scan,
                  icon: const Icon(Icons.qr_code_scanner),
                  label: const Text('Scan the QR on the TV'),
                ),
                const SizedBox(height: 20),
                const Center(child: Hint('or enter the room code')),
                const SizedBox(height: 8),
                _codeField(),
                const SizedBox(height: 12),
                Theme(
                  data: Theme.of(context)
                      .copyWith(dividerColor: Colors.transparent),
                  child: ExpansionTile(
                    tilePadding: const EdgeInsets.symmetric(horizontal: 4),
                    childrenPadding: const EdgeInsets.fromLTRB(4, 0, 4, 12),
                    title: const Text(
                      'Advanced',
                      style: TextStyle(color: GnColors.muted, fontSize: 14),
                    ),
                    children: [
                      TextField(
                        controller: _address,
                        keyboardType: TextInputType.url,
                        autocorrect: false,
                        decoration: const InputDecoration(
                          labelText: 'Splitscreen Club address',
                          hintText: '192.168.1.20:7913',
                        ),
                        onSubmitted: _busy ? null : openLink,
                      ),
                      const SizedBox(height: 12),
                      OutlinedButton(
                        onPressed: _busy ? null : () => openLink(_address.text),
                        child: Text(_busy ? 'Connecting…' : 'Connect'),
                      ),
                      const SizedBox(height: 8),
                      const Hint(
                        'The address is printed under the QR in the lobby.',
                      ),
                    ],
                  ),
                ),
                if (state.host != null) _knownHost(),
                const SizedBox(height: 24),
                PlayerSetup(state: state),
                const SizedBox(height: 24),
                const Center(child: Hint('No room yet?')),
                const SizedBox(height: 8),
                OutlinedButton.icon(
                  style: OutlinedButton.styleFrom(
                    minimumSize: const Size.fromHeight(48),
                  ),
                  onPressed: () => hostRoom(context, state.cloud),
                  icon: const Icon(Icons.tv),
                  label: Text(hostRoomLabel()),
                ),
              ],
            ),
          ),
        ),
      ];

  /// The Splitscreen Club PC this phone last used on Wi-Fi. Small: it may
  /// be off or in another house; the code and QR above work either way.
  Widget _knownHost() {
    final down = state.sessionError != null;
    return Padding(
      key: const ValueKey('known-host'),
      padding: const EdgeInsets.only(top: 12),
      child: Row(
        children: [
          Icon(
            down ? Icons.wifi_off : Icons.wifi,
            size: 18,
            color: down ? GnColors.warn : GnColors.muted,
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Hint(
              down
                  ? 'Last Splitscreen Club PC (${state.host!.authority}) is not reachable.'
                  : 'On Wi-Fi with Splitscreen Club at ${state.host!.authority}.',
            ),
          ),
          TextButton(
            onPressed: _busy
                ? null
                : () => _run(() async {
                      await state.disconnect();
                      return 'Forgot that Splitscreen Club PC.';
                    }),
            child: const Text('Forget'),
          ),
        ],
      ),
    );
  }

  List<Widget> _roomCards() {
    final s = state.session;
    final linked = s?.linked ?? false;
    final waiting = s?.waiting ?? false;
    return [
      if (waiting) ...joinSteps(state),
      Section(
        title: 'Your session',
        children: [
          Row(
            children: [
              Icon(
                state.sessionError != null
                    ? Icons.wifi_off
                    : linked
                        ? Icons.check_circle
                        : Icons.link_off,
                color: state.sessionError != null
                    ? GnColors.warn
                    : linked
                        ? GnColors.ok
                        : GnColors.muted,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  state.sessionError ??
                      (linked
                          ? 'Connected as ${s!.playerName ?? state.name}'
                          : waiting
                              ? 'Waiting for pickup in the lobby'
                              : 'Not linked to a character yet'),
                  style: const TextStyle(
                    fontSize: 16,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 8),
          Hint(
            state.sessionError != null
                ? 'Showing what this phone last knew. It updates when Splitscreen Club is reachable again.'
                : linked
                    ? '${s!.seat == null ? 'Your profile is linked to this party.' : 'Player ${s.seat! + 1}.'} '
                        'Your name and face follow you into every game.'
                    : waiting
                        ? 'Walk your character to your profile door in the lobby and stand there to connect.'
                        : 'Enter the room code from the lobby, or scan the QR above your character.',
          ),
          const SizedBox(height: 12),
          _Facts(
            rows: [
              ('Players in the party', s == null ? '—' : '${s.players}'),
              if (!linked)
                (
                  'Current game',
                  s == null
                      ? '—'
                      : s.currentTitle == null
                          ? 'In the lobby'
                          : '${s.currentTitle} · ${s.currentPhase}',
                ),
            ],
          ),
          if (waiting) ...[
            const SizedBox(height: 12),
            OutlinedButton(
              onPressed: _busy
                  ? null
                  : () => _run(() async {
                        await state.cancelPickup();
                        return 'Pickup cancelled.';
                      }),
              child: const Text('Cancel pickup'),
            ),
          ],
        ],
      ),
      if (linked) RoomLogPeek(state: state),
      if (waiting) _phoneSeatCard(asked: false),
      if (!linked && !waiting)
        Section(
          title: 'Room code',
          children: [
            _codeField(),
            _rememberBox(),
            const Hint(
              'The first player to join becomes this Splitscreen Club’s main player '
              'and returns next time.',
            ),
          ],
        ),
      if (linked || waiting)
        Section(
          children: [
            SwitchListTile(
              contentPadding: EdgeInsets.zero,
              value: s!.mainPlayer,
              onChanged: _busy
                  ? null
                  : (v) => _run(() async {
                        await state.setMainPlayer(v);
                        return v
                            ? 'You are the main player on this Splitscreen Club.'
                            : 'Your player will no longer appear automatically.';
                      }),
              title: const Text('Main player on this Splitscreen Club'),
              subtitle: const Text(
                'Wait at the door when Splitscreen Club starts.',
              ),
            ),
            if (!s.mainPlayer)
              SwitchListTile(
                contentPadding: EdgeInsets.zero,
                value: s.remembered,
                onChanged: _busy
                    ? null
                    : (v) => _run(() async {
                          await state.setRemember(v);
                          return v
                              ? 'Your player will be waiting here next time.'
                              : 'Your player will no longer be remembered here.';
                        }),
                title: const Text('Remember me on this Splitscreen Club'),
                subtitle: const Text(
                  'Return as a guest without becoming the main player.',
                ),
              ),
            if (linked) ...[
              const SizedBox(height: 4),
              OutlinedButton.icon(
                onPressed: _busy
                    ? null
                    : () => _run(() async {
                          await state.leaveCharacter();
                          return 'You left your character. Your faces stay on this phone.';
                        }),
                icon: const Icon(Icons.logout, size: 18),
                label: const Text('Leave this character'),
              ),
            ],
          ],
        ),
      Section(
        children: [
          Row(
            children: [
              const Icon(Icons.wifi, color: GnColors.muted, size: 20),
              const SizedBox(width: 8),
              Expanded(
                child: Hint('Splitscreen Club at ${state.host!.authority}'),
              ),
              TextButton(
                onPressed: _busy ? null : scan,
                child: const Text('Scan again'),
              ),
              // Linked, Leave room at the bottom does this.
              if (!linked)
                TextButton(
                  onPressed: _busy
                      ? null
                      : () => _run(() async {
                            await state.disconnect();
                            return 'Disconnected. Your player is kept on this phone.';
                          }),
                  child: const Text('Leave'),
                ),
            ],
          ),
        ],
      ),
    ];
  }
}

class _Facts extends StatelessWidget {
  final List<(String, String)> rows;
  const _Facts({required this.rows});
  @override
  Widget build(BuildContext context) => Column(
        children: [
          for (final (label, value) in rows)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 4),
              child: Row(
                children: [
                  Expanded(child: Hint(label)),
                  const SizedBox(width: 12),
                  ConstrainedBox(
                    constraints: const BoxConstraints(maxWidth: 180),
                    child: Text(
                      value,
                      textAlign: TextAlign.end,
                      style: const TextStyle(fontWeight: FontWeight.w600),
                    ),
                  ),
                ],
              ),
            ),
        ],
      );
}

/// Open the browser host following room [code]'s games (/play/?follow=).
/// Only a browser that can host gets here: its own site's /play/.
Future<void> playOnThisScreen(String code) => launchUrl(
      Uri.parse(
        '${Uri.base.origin}/play/?follow=${Uri.encodeQueryComponent(code)}',
      ),
      webOnlyWindowName: '_self',
    );
