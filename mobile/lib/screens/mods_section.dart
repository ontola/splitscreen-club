import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show Clipboard, ClipboardData;
import 'package:share_plus/share_plus.dart';

import '../account.dart';
import '../api.dart';
import '../room_controls.dart';
import '../theme.dart';

/// Games whose makers let players' mods change them while they run (warp
/// engine/docs/mods.md). Others show no Mods section.
const modGames = {'spellstorm'};

/// Mods in a game's settings sheet: everyone's mods at this table, each
/// with a switch that takes effect while the game runs, and a button to
/// make a new one with the Assistant.
class ModsSection extends StatefulWidget {
  /// The room's controls; without them (or outside a room) the player's own
  /// mods are listed, switched off.
  final RoomControls? controls;
  final String game;
  final CloudApi? cloud;
  final bool signedIn;

  /// Opens the Assistant on a mod (new or existing) of this game.
  final void Function(String id, String title)? onEdit;

  const ModsSection(
      {super.key,
      this.controls,
      required this.game,
      this.cloud,
      this.signedIn = false,
      this.onEdit});

  @override
  State<ModsSection> createState() => _ModsSectionState();
}

class _ModsSectionState extends State<ModsSection> {
  List<TableMod>? _mods;
  final Map<String, bool> _switching = {};
  String? _error;
  Timer? _poll;
  bool _making = false;

  /// False when there is no table to switch mods on at.
  bool _atTable = false;

  @override
  void initState() {
    super.initState();
    _load();
    _poll = Timer.periodic(const Duration(seconds: 4), (_) => _load());
  }

  @override
  void dispose() {
    _poll?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    if (_switching.isNotEmpty) return;
    List<TableMod>? mods;
    var atTable = false;
    try {
      // A room without mods (a LAN room) shows nothing; outside a room the
      // player's own mods are listed.
      final controls = widget.controls;
      if (controls != null) {
        mods = await controls.mods(widget.game);
        atTable = mods != null;
      } else {
        mods = await _own();
      }
    } catch (_) {
      return; // The next poll tries again.
    }
    if (mounted && _switching.isEmpty) {
      setState(() {
        _mods = mods;
        _atTable = atTable;
      });
    }
  }

  /// The player's own mods for this game, when there is no table.
  Future<List<TableMod>> _own() async {
    final cloud = widget.cloud;
    if (cloud == null) return const [];
    final j = await cloud.request(
        'GET', '/v1/me/mods?game=${Uri.encodeQueryComponent(widget.game)}');
    final list = j is Map && j['mods'] is List ? j['mods'] as List : const [];
    return [
      for (final m in list)
        if (m is Map && m['id'] is String)
          TableMod(
              id: m['id'] as String,
              title: m['title'] is String
                  ? m['title'] as String
                  : m['id'] as String,
              mine: true)
    ];
  }

  String _key(TableMod m) => '${m.seat}/${m.id}';

  Future<void> _switch(TableMod mod, bool on) async {
    setState(() {
      _switching[_key(mod)] = on;
      _error = null;
    });
    try {
      await widget.controls!.switchMod(widget.game, mod, on);
    } catch (e) {
      if (mounted) {
        setState(() =>
            _error = e is ApiError ? e.message : 'Could not switch that mod.');
      }
    }
    if (!mounted) return;
    setState(() => _switching.remove(_key(mod)));
    await _load();
  }

  Future<void> _new() async {
    final cloud = widget.cloud;
    if (cloud == null) return;
    final title = await showDialog<String>(
        context: context,
        builder: (context) {
          final text = TextEditingController();
          return AlertDialog(
            title: const Text('New mod'),
            content: TextField(
              key: const ValueKey('new-mod-name'),
              controller: text,
              autofocus: true,
              maxLength: 80,
              decoration: const InputDecoration(
                  hintText: 'Twice the monsters', labelText: 'Name'),
              onSubmitted: (v) => Navigator.pop(context, v),
            ),
            actions: [
              TextButton(
                  onPressed: () => Navigator.pop(context),
                  child: const Text('Cancel')),
              FilledButton(
                  onPressed: () => Navigator.pop(context, text.text),
                  child: const Text('Make')),
            ],
          );
        });
    if (title == null || title.trim().isEmpty || !mounted) return;
    setState(() {
      _making = true;
      _error = null;
    });
    try {
      final j = await cloud.request('POST', '/v1/me/mods',
          body: {'game': widget.game, 'title': title.trim()},
          errors: {400: 'Give it a shorter name.'});
      final id = j is Map ? j['id'] as String? : null;
      await _load();
      if (id != null) widget.onEdit?.call(id, title.trim());
    } catch (e) {
      if (mounted) {
        setState(() =>
            _error = e is ApiError ? e.message : 'Could not make that mod.');
      }
    } finally {
      if (mounted) setState(() => _making = false);
    }
  }

  /// A fixed copy of your mod under a code, in the share sheet (or copied).
  Future<void> _share(TableMod mod) async {
    final cloud = widget.cloud;
    if (cloud == null) return;
    try {
      final j = await cloud.request('POST', '/v1/me/mods/${mod.id}/share',
          errors: {409: 'Ask the Assistant to make something first.'});
      final url = j is Map ? j['url'] as String? : null;
      final code = j is Map ? j['code'] as String? : null;
      if (url == null || code == null) return;
      final text =
          'Try my mod "${mod.title}": $url (in the app: game settings > Mods > Add with a code > $code)';
      try {
        final r = await SharePlus.instance
            .share(ShareParams(text: text, subject: 'A Splitscreen Club mod'));
        if (r.status != ShareResultStatus.unavailable) return;
      } catch (_) {/* No share sheet here: copy instead. */}
      await Clipboard.setData(ClipboardData(text: text));
      if (mounted) toast(context, 'Copied. Code $code');
    } catch (e) {
      if (mounted) {
        setState(() =>
            _error = e is ApiError ? e.message : 'Could not share that mod.');
      }
    }
  }

  /// Someone's shared mod, by its code or link, becomes one of yours.
  Future<void> _addCode() async {
    final cloud = widget.cloud;
    if (cloud == null) return;
    final code = await showDialog<String>(
        context: context,
        builder: (context) {
          final text = TextEditingController();
          return AlertDialog(
            title: const Text('Add a shared mod'),
            content: TextField(
              key: const ValueKey('mod-code'),
              controller: text,
              autofocus: true,
              textCapitalization: TextCapitalization.characters,
              decoration: const InputDecoration(
                  labelText: 'Code or link', hintText: 'K7MX4P'),
              onSubmitted: (v) => Navigator.pop(context, v),
            ),
            actions: [
              TextButton(
                  onPressed: () => Navigator.pop(context),
                  child: const Text('Cancel')),
              FilledButton(
                  onPressed: () => Navigator.pop(context, text.text),
                  child: const Text('Add')),
            ],
          );
        });
    if (code == null || code.trim().isEmpty || !mounted) return;
    setState(() => _error = null);
    try {
      final j = await cloud.request('POST', '/v1/me/mods/add',
          body: {'code': code.trim()}, errors: {404: 'No mod has that code.'});
      if (j is Map && j['game'] != widget.game) {
        if (mounted) {
          toast(context, 'Added. It is a mod for another game: find it there.');
        }
        return;
      }
      if (mounted) {
        toast(context, 'Added to your mods. Switch it on to play it.');
      }
      await _load();
    } catch (e) {
      if (mounted) {
        setState(
            () => _error = e is ApiError ? e.message : 'Could not add that.');
      }
    }
  }

  Widget? _ownMenu(TableMod m) {
    if (!m.mine || widget.cloud == null) return null;
    return PopupMenuButton<String>(
      key: ValueKey('mod-menu-${m.id}'),
      tooltip: 'More for ${m.title}',
      onSelected: (v) =>
          v == 'share' ? _share(m) : widget.onEdit?.call(m.id, m.title),
      itemBuilder: (_) => [
        if (widget.onEdit != null)
          const PopupMenuItem(
              value: 'edit', child: Text('Change with the Assistant')),
        const PopupMenuItem(value: 'share', child: Text('Share')),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final mods = _mods;
    if (mods == null) return const SizedBox.shrink();
    return Section(
      key: const ValueKey('mods-section'),
      title: 'Mods',
      children: [
        for (final m in mods)
          SwitchListTile(
            key: ValueKey('mod-${m.id}'),
            contentPadding: EdgeInsets.zero,
            title: Text(m.title),
            subtitle: Text(
                m.mine
                    ? 'Yours'
                    : m.player.isEmpty
                        ? 'Its maker left'
                        : 'By ${m.player}',
                style: const TextStyle(color: GnColors.muted, fontSize: 13)),
            secondary: _ownMenu(m),
            value: _switching[_key(m)] ?? m.on,
            onChanged: !_atTable || _switching.containsKey(_key(m))
                ? null
                : (on) => _switch(m, on),
          ),
        if (mods.isEmpty)
          Hint(!_atTable
              ? widget.cloud == null
                  ? 'Sign in to make mods for this game with the Assistant.'
                  : 'You have no mods for this game yet.'
              : 'Nobody at this table has a mod for this game yet.'),
        if (!_atTable && mods.isNotEmpty)
          const Hint('Join a room to switch a mod on while you play.'),
        if (_error case final error?)
          Text(error,
              key: const ValueKey('mods-error'),
              style: TextStyle(color: Theme.of(context).colorScheme.error)),
        const SizedBox(height: 8),
        if (widget.signedIn && widget.cloud != null)
          Wrap(spacing: 8, runSpacing: 8, children: [
            OutlinedButton.icon(
              key: const ValueKey('new-mod'),
              onPressed: _making ? null : _new,
              icon: const Icon(Icons.add),
              label: const Text('New mod'),
            ),
            TextButton(
              key: const ValueKey('add-mod-code'),
              onPressed: _addCode,
              child: const Text('Add with a code'),
            ),
          ]),
        const SizedBox(height: 4),
        const Hint('A mod changes the game while you play. Switch it off and '
            'the game is as before. New monsters or levels start with the next run.'),
      ],
    );
  }
}
