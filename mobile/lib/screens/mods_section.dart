import 'dart:async';

import 'package:flutter/material.dart';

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
  final RoomControls controls;
  final String game;
  final CloudApi? cloud;
  final bool signedIn;

  /// Opens the Assistant on a mod (new or existing) of this game.
  final void Function(String id, String title)? onEdit;

  const ModsSection(
      {super.key,
      required this.controls,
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
    try {
      mods = await widget.controls.mods(widget.game);
    } catch (_) {
      return; // The next poll tries again.
    }
    if (mounted && _switching.isEmpty) setState(() => _mods = mods);
  }

  String _key(TableMod m) => '${m.seat}/${m.id}';

  Future<void> _switch(TableMod mod, bool on) async {
    setState(() {
      _switching[_key(mod)] = on;
      _error = null;
    });
    try {
      await widget.controls.switchMod(widget.game, mod, on);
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
            secondary: m.mine && widget.onEdit != null
                ? IconButton(
                    tooltip: 'Change ${m.title} with the Assistant',
                    icon: const Icon(Icons.auto_awesome_outlined),
                    onPressed: () => widget.onEdit!(m.id, m.title))
                : null,
            value: _switching[_key(m)] ?? m.on,
            onChanged:
                _switching.containsKey(_key(m)) ? null : (on) => _switch(m, on),
          ),
        if (mods.isEmpty)
          const Hint('Nobody at this table has a mod for this game yet.'),
        if (_error case final error?)
          Text(error,
              key: const ValueKey('mods-error'),
              style: TextStyle(color: Theme.of(context).colorScheme.error)),
        const SizedBox(height: 8),
        if (widget.signedIn && widget.cloud != null)
          OutlinedButton.icon(
            key: const ValueKey('new-mod'),
            onPressed: _making ? null : _new,
            icon: const Icon(Icons.add),
            label: const Text('New mod'),
          ),
        const SizedBox(height: 4),
        const Hint('A mod changes the game while you play. Switch it off and '
            'the game is as before. New monsters or levels start with the next run.'),
      ],
    );
  }
}
