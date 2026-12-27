import 'dart:async';

import 'package:flutter/material.dart';

import '../account.dart';
import '../api.dart' show ApiError;
import '../navigation/browse_page.dart';
import '../room_controls.dart';
import '../theme.dart';
import 'catalog_view.dart' show GameCover;
import 'game_detail_screen.dart';

/// Staff only: games of other makers that wait for a decision. Nothing when
/// none do.
class ReviewSection extends StatefulWidget {
  final CloudApi cloud;

  /// The room this player sits in now, or null.
  final RoomControls? Function() controls;
  const ReviewSection({super.key, required this.cloud, required this.controls});

  @override
  State<ReviewSection> createState() => _ReviewSectionState();
}

class _ReviewSectionState extends State<ReviewSection> {
  List<SubmittedGame> _games = const [];
  late final AppLifecycleListener _resume =
      AppLifecycleListener(onResume: _load);

  @override
  void initState() {
    super.initState();
    _resume;
    _load();
  }

  @override
  void dispose() {
    _resume.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      final games = await widget.cloud.submittedGames();
      if (mounted) setState(() => _games = games);
    } on ApiError {
      // Offline: the next visit tries again.
    }
  }

  Future<void> _open(SubmittedGame game) async {
    FocusManager.instance.primaryFocus?.unfocus();
    await Navigator.of(context).push(MaterialPageRoute<void>(
        settings: browsePage,
        builder: (_) => GameDetailScreen(
            game: game.game,
            review: ReviewPanel(
                submitted: game,
                cloud: widget.cloud,
                controls: widget.controls))));
    // Put live, sent back, or a newer build arrived.
    if (mounted) unawaited(_load());
  }

  @override
  Widget build(BuildContext context) {
    if (_games.isEmpty) return const SizedBox.shrink();
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Section(title: 'Waiting for your review', children: [
        for (final game in _games)
          ListTile(
            key: ValueKey('review-${game.id}'),
            contentPadding: EdgeInsets.zero,
            leading: SizedBox(
                width: 72,
                height: 44,
                child: ClipRRect(
                    borderRadius: BorderRadius.circular(6),
                    child: GameCover(game: game.game))),
            title: Text(game.game.title),
            subtitle: Text('by ${game.game.developer}'),
            trailing: const Icon(Icons.chevron_right),
            onTap: () => _open(game),
          ),
      ]),
    );
  }
}

/// Play it on the TV, then put it live or send it back.
class ReviewPanel extends StatefulWidget {
  final SubmittedGame submitted;
  final CloudApi cloud;
  final RoomControls? Function() controls;
  const ReviewPanel(
      {super.key,
      required this.submitted,
      required this.cloud,
      required this.controls});

  @override
  State<ReviewPanel> createState() => _ReviewPanelState();
}

class _ReviewPanelState extends State<ReviewPanel> {
  static const _every = Duration(seconds: 3);

  /// A host that has not shown the game after this long probably cannot.
  static const _patience = Duration(seconds: 45);
  static const _giveUp = Duration(minutes: 10);

  Timer? _poll;
  DateTime? _asked;
  bool _busy = false;
  String? _status;

  SubmittedGame get game => widget.submitted;

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() task) async {
    setState(() => _busy = true);
    try {
      await task();
    } on ApiError catch (e) {
      if (mounted) setState(() => _status = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// The room's host fetches the build by itself once this player is one of
  /// its testers; this waits for it and then starts it.
  Future<void> _play() async {
    if (widget.controls() == null) {
      setState(() => _status = 'Join a Splitscreen Club first: open it on a '
          'Windows PC or Mac and scan the code. Then come back here.');
      return;
    }
    await _run(() async {
      await widget.cloud.reviewGame(game, 'test');
      if (!mounted) return;
      _asked = DateTime.now();
      _status = 'Getting the game to the TV…';
      _poll?.cancel();
      _poll = Timer(Duration.zero, _look);
    });
  }

  Future<void> _look() async {
    final controls = widget.controls();
    if (!mounted) return;
    if (controls == null) return _stop('You left the room.');
    var again = true;
    try {
      final host = (await controls.games())
          .where((entry) => entry.id == game.id)
          .firstOrNull;
      if (!mounted) return;
      final waited = DateTime.now().difference(_asked!);
      if (host?.state == 'playing') {
        again = false;
        _stop('It is on the TV now.');
      } else if (host != null && host.playable) {
        again = false;
        await controls.playNext(host.id, start: true);
        _stop('It starts on the TV.');
      } else if (waited > _giveUp) {
        again = false;
        _stop('The TV did not get the game. Try again.');
      } else if (host?.reason case final reason?) {
        setState(() => _status = 'It is on the TV, but cannot start: $reason.');
      } else if (host == null && waited > _patience) {
        setState(() => _status = 'Still waiting for the TV. A large game takes '
            'a while. It only runs in the $_systems.');
      }
    } on ApiError catch (e) {
      if (!again) _stop(e.message);
      // Otherwise the next look may work.
    }
    if (again && mounted) _poll = Timer(_every, _look);
  }

  void _stop(String status) {
    _poll?.cancel();
    _poll = null;
    if (mounted) setState(() => _status = status);
  }

  String get _systems {
    const names = {'windows': 'Windows', 'mac': 'Mac', 'linux': 'Linux'};
    final known = [
      for (final MapEntry(:key, :value) in names.entries)
        if (game.platforms.contains(key)) value
    ];
    return known.isEmpty ? 'desktop app' : '${known.join(' or ')} app';
  }

  Future<void> _publish() async {
    final yes = await showDialog<bool>(
        context: context,
        builder: (context) => AlertDialog(
              title: Text('Put ${game.game.title} live?'),
              content: const Text('Everyone can find and play it.'),
              actions: [
                TextButton(
                    onPressed: () => Navigator.pop(context, false),
                    child: const Text('Cancel')),
                FilledButton(
                    onPressed: () => Navigator.pop(context, true),
                    child: const Text('Put live')),
              ],
            ));
    if (yes != true || !mounted) return;
    await _run(() async {
      final live = await widget.cloud.reviewGame(game, 'publish');
      _leave(live
          ? '${game.game.title} is live'
          : '${game.game.title} goes live after the malware scan');
    });
  }

  Future<void> _sendBack() async {
    final note = await showDialog<String>(
        context: context, builder: (_) => const _SendBackDialog());
    if (note == null || !mounted) return;
    await _run(() async {
      await widget.cloud.reviewGame(game, 'return', note: note);
      _leave('Sent back to ${game.game.developer}');
    });
  }

  void _leave(String message) {
    if (!mounted) return;
    toast(context, message);
    Navigator.of(context).pop();
  }

  @override
  Widget build(BuildContext context) {
    final waiting = _poll != null;
    final infected = game.scan == 'infected';
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Row(children: [
        Icon(
            switch (game.scan) {
              'clean' || 'allowed' => Icons.verified_user_outlined,
              'infected' => Icons.warning_amber,
              _ => Icons.hourglass_empty,
            },
            size: 18,
            color: infected ? GnColors.accent : GnColors.muted),
        const SizedBox(width: 8),
        Expanded(
            child: Hint(switch (game.scan) {
          'clean' => 'No malware found',
          'allowed' => 'Allowed after a scan warning',
          'infected' => 'Possible malware: ${game.found ?? 'unknown'}',
          _ => 'Being scanned for malware',
        })),
      ]),
      const SizedBox(height: 12),
      FilledButton.icon(
        key: const ValueKey('review-play'),
        style: FilledButton.styleFrom(minimumSize: const Size.fromHeight(50)),
        onPressed: _busy || waiting || infected ? null : _play,
        icon: _busy || waiting
            ? const SizedBox.square(
                dimension: 16, child: CircularProgressIndicator(strokeWidth: 2))
            : const Icon(Icons.tv),
        label: const Text('Play on the TV'),
      ),
      if (_status case final status?) ...[
        const SizedBox(height: 8),
        Semantics(liveRegion: true, child: Hint(status)),
      ],
      const SizedBox(height: 8),
      Row(children: [
        Expanded(
            child: OutlinedButton(
                style: OutlinedButton.styleFrom(
                    minimumSize: const Size.fromHeight(48)),
                onPressed: _busy ? null : _sendBack,
                child: const Text('Send back'))),
        const SizedBox(width: 8),
        Expanded(
            child: OutlinedButton(
                style: OutlinedButton.styleFrom(
                    minimumSize: const Size.fromHeight(48)),
                onPressed: _busy || infected ? null : _publish,
                child: const Text('Put live'))),
      ]),
      for (final fact in [game.contact, game.repository, game.notes])
        if (fact != null) ...[const SizedBox(height: 8), Hint(fact)],
    ]);
  }
}

class _SendBackDialog extends StatefulWidget {
  const _SendBackDialog();

  @override
  State<_SendBackDialog> createState() => _SendBackDialogState();
}

class _SendBackDialogState extends State<_SendBackDialog> {
  final _note = TextEditingController();

  @override
  void dispose() {
    _note.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AlertDialog(
        title: const Text('What should change?'),
        content: TextField(
          controller: _note,
          autofocus: true,
          minLines: 3,
          maxLines: 8,
          maxLength: 4000,
          textCapitalization: TextCapitalization.sentences,
          onChanged: (_) => setState(() {}),
          decoration:
              const InputDecoration(hintText: 'The maker gets this by email'),
        ),
        actions: [
          TextButton(
              onPressed: () => Navigator.pop(context),
              child: const Text('Cancel')),
          FilledButton(
              onPressed: _note.text.trim().isEmpty
                  ? null
                  : () => Navigator.pop(context, _note.text.trim()),
              child: const Text('Send')),
        ],
      );
}
