import 'package:flutter/material.dart';

import '../app_state.dart';
import '../player_face.dart';
import '../theme.dart';

/// Asks a new player for a name before a scanned room shows them on the TV.
/// Leaving it empty keeps the random name; either way it asks only once.
Future<void> askName(BuildContext context, AppState state,
    {String button = 'Join room'}) async {
  final input = TextEditingController();
  final name = await showDialog<String>(
      context: context,
      barrierDismissible: false,
      builder: (context) {
        void done() => Navigator.pop(context, input.text.trim());
        // Above the keyboard a small phone has little room: drop the face
        // first, then all but the field and the button.
        final media = MediaQuery.of(context);
        final room = (media.size.height - media.viewInsets.bottom) /
            media.textScaler.scale(1);
        final small = room < 420;
        final tiny = room < 260;
        final edge = tiny ? 12.0 : 24.0;
        return AlertDialog(
          key: const ValueKey('name-dialog'),
          // Whatever still does not fit scrolls. Without this the button is
          // drawn on top of the name field.
          scrollable: true,
          insetPadding:
              EdgeInsets.symmetric(horizontal: 40, vertical: tiny ? 4 : 24),
          title: tiny
              ? null
              : const Text("What's your name?", textAlign: TextAlign.center),
          contentPadding: EdgeInsets.fromLTRB(24, tiny ? edge : 16, 24, 0),
          content: Column(mainAxisSize: MainAxisSize.min, children: [
            if (!small) ...[
              SizedBox.square(
                dimension: 72,
                child: FittedBox(
                    child: PlayerFaceIcon(
                        face: state.face, skin: state.skinColor)),
              ),
              const SizedBox(height: 8),
            ],
            if (!tiny) ...[
              Text(
                  'Everyone in the room sees it on the TV. '
                  'Leave it empty to play as ${state.name}.',
                  textAlign: TextAlign.center,
                  style: const TextStyle(color: GnColors.muted)),
              const SizedBox(height: 12),
            ],
            TextField(
              controller: input,
              autofocus: true,
              maxLength: 20,
              textAlign: TextAlign.center,
              textCapitalization: TextCapitalization.words,
              textInputAction: TextInputAction.go,
              style: const TextStyle(fontSize: 22, fontWeight: FontWeight.w700),
              // The random name is not the hint: it reads as already filled in.
              decoration: InputDecoration(
                  counterText: '',
                  isDense: tiny,
                  hintText: 'Type your name',
                  hintStyle: const TextStyle(
                      fontSize: 18,
                      fontWeight: FontWeight.w400,
                      color: GnColors.muted)),
              onSubmitted: (_) => done(),
            ),
          ]),
          actionsPadding: EdgeInsets.fromLTRB(24, tiny ? 8 : 16, 24, edge),
          actions: [
            SizedBox(
              width: double.infinity,
              child: FilledButton(onPressed: done, child: Text(button)),
            ),
          ],
        );
      });
  // The dialog's exit animation can still use its text controller.
  Future<void>.delayed(const Duration(milliseconds: 300), input.dispose);
  if (name != null && name.isNotEmpty) {
    state.setName(name);
  } else {
    state.keepName();
  }
}
