import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../app_state.dart';
import '../theme.dart';
import '../layout.dart';
import '../navigation/open_website.dart';

/// Sign in with a GameNight account: GameNight emails a 6-digit code.
/// Pops with true once signed in.
class SignInScreen extends StatefulWidget {
  final AppState state;

  /// Why the player is asked, e.g. to join a room with its code.
  final String? reason;
  const SignInScreen({super.key, required this.state, this.reason});

  @override
  State<SignInScreen> createState() => _SignInScreenState();
}

class _SignInScreenState extends State<SignInScreen> {
  late final _email =
      TextEditingController(text: widget.state.accountEmail ?? '');
  final _code = TextEditingController();
  bool _sent = false;
  bool _busy = false;
  bool _completed = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    widget.state.addListener(_signedInElsewhere);
  }

  /// The link in the email can finish the sign-in while this screen is open.
  void _signedInElsewhere() {
    if (widget.state.signedIn && !widget.state.signingIn && !_busy) _finish();
  }

  void _finish() {
    if (!mounted || _completed) return;
    final route = ModalRoute.of(context);
    // Popped routes stay mounted during their exit animation. Further account
    // updates must never pop the home screen underneath this screen.
    if (route == null || !route.isActive || route.isFirst) return;
    _completed = true;
    if (route.isCurrent) {
      Navigator.of(context).pop(true);
    } else {
      Navigator.of(context).removeRoute(route, true);
    }
  }

  @override
  void dispose() {
    widget.state.removeListener(_signedInElsewhere);
    _email.dispose();
    _code.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() action) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _error = null;
    });
    try {
      await action();
    } catch (e) {
      if (mounted) setState(() => _error = e.toString());
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _send() => _run(() async {
        await widget.state.requestSignInCode(_email.text);
        if (mounted) setState(() => _sent = true);
      });

  Future<void> _verify() => _run(() async {
        final message = await widget.state.verifySignInCode(_code.text);
        if (!mounted) return;
        toast(context, message);
        _finish();
      });

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('Sign in')),
      body: ContentWidth(
          child: ListView(padding: const EdgeInsets.all(16), children: [
        Section(title: 'Your Splitscreen Club account', children: [
          Hint(widget.reason ??
              'Keep your name and faces on every device, and join rooms with their code.'),
          if (kIsWeb) ...[
            const SizedBox(height: 8),
            const Hint(
                'Enter the code from your email here to keep playing in this tab.'),
          ],
          const SizedBox(height: 16),
          TextField(
            controller: _email,
            enabled: !_sent && !_busy,
            keyboardType: TextInputType.emailAddress,
            autocorrect: false,
            autofillHints: const [AutofillHints.email],
            decoration: const InputDecoration(labelText: 'Email'),
            onSubmitted: (_) => _send(),
          ),
          const SizedBox(height: 4),
          Wrap(crossAxisAlignment: WrapCrossAlignment.center, children: [
            const Hint('By signing in you accept the'),
            TextButton(
                onPressed: () => openWebsite(widget.state.cloud, '/docs/terms'),
                child: const Text('terms')),
            const Hint('and'),
            TextButton(
                onPressed: () =>
                    openWebsite(widget.state.cloud, '/docs/privacy'),
                child: const Text('privacy policy')),
          ]),
          const SizedBox(height: 8),
          if (!_sent)
            FilledButton(
              onPressed: _busy ? null : _send,
              child: Text(_busy ? 'Sending…' : 'Email me a code'),
            )
          else ...[
            Hint('We sent a 6-digit code to ${_email.text.trim()}. '
                'Open the email link on this device, or paste the code here. It expires in 10 minutes.'),
            const SizedBox(height: 12),
            TextField(
              controller: _code,
              autofocus: true,
              keyboardType: TextInputType.number,
              maxLength: 6,
              textAlign: TextAlign.center,
              style: const TextStyle(
                  fontSize: 26, letterSpacing: 8, fontFamily: 'monospace'),
              inputFormatters: [FilteringTextInputFormatter.digitsOnly],
              decoration:
                  const InputDecoration(hintText: '······', counterText: ''),
              onChanged: (v) {
                if (v.length == 6) _verify();
              },
            ),
            const SizedBox(height: 12),
            FilledButton(
              onPressed: _busy ? null : _verify,
              child: Text(_busy ? 'Signing in…' : 'Sign in'),
            ),
            TextButton(
              onPressed: _busy
                  ? null
                  : () => setState(() {
                        _sent = false;
                        _code.clear();
                      }),
              child: const Text('Use another email or send a new code'),
            ),
          ],
          if (_error != null) ...[
            const SizedBox(height: 8),
            Text(_error!, style: const TextStyle(color: GnColors.warn)),
          ],
        ]),
      ])),
    );
  }
}
